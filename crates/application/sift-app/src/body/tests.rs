use super::*;

/// A synced message from the recorded corpus, in an account called `mail`.
fn a_synced_message(app: &mut App) -> LocalId {
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    listed.first().expect("the corpus has a message").0
}

fn document(ticket: u64, message: LocalId) -> Request {
    Request {
        ticket,
        message,
        kind: Kind::Document {
            dark: false,
            increased_contrast: false,
        },
    }
}

/// #258 — a body NFR-14's cache holds opens with no provider asked and no adapter lent:
/// the account's adapter is out with a job the whole time, and the request is still
/// answered by the render alone, with the body, and the job's lend is untouched.
#[test]
fn a_cached_body_opens_without_a_lend() {
    let mut app = App::new();
    let id = a_synced_message(&mut app);
    // The first open fetches, and keeps what it fetched.
    let first = app.open_document(id, false, false).expect("opened");
    assert!(app.close_document(&first.token));
    let hits = app.body_cache_report().hits;

    // A job has the account: its adapter is out.
    let account = app.account("mail").expect("open");
    account.lent = true;
    let adapter = account.adapter.take();

    assert!(
        !app.ask_drawing(document(1, id)),
        "a cached body was queued for a provider"
    );
    let answered = app.take_answered();
    assert_eq!(answered.len(), 1);
    let Ok(Answer::Document(opened)) = &answered[0].result else {
        panic!("the cached body did not open: {:?}", answered[0].result);
    };
    // Each document's addresses carry its own token (#279), so the two compare without it.
    assert_eq!(
        opened.html.replace(&opened.token, ""),
        first.html.replace(&first.token, ""),
        "the cache rendered a different body"
    );
    assert_eq!(app.body_cache_report().hits, hits + 1);
    // And the attachment list under it is read from the structure the open used.
    assert!(!app.request_body(Request {
        ticket: 2,
        message: id,
        kind: Kind::Attachments,
    }));
    assert!(matches!(
        app.take_answered()[0].result,
        Ok(Answer::Attachments(_))
    ));

    let account = app.account("mail").expect("open");
    assert!(
        account.lent && account.adapter.is_none(),
        "the job's lend was touched"
    );
    account.adapter = adapter;
    account.lent = false;
}

/// The application, held by a sync as the worker holds it — and a person who clicks the
/// message once the sync has the account out.
struct Clicking<'a> {
    app: &'a mut App,
    click: Option<Request>,
    /// Whether the account was still lent to the sync when the answer was made.
    lent_when_answered: Option<bool>,
}

impl Locked for Clicking<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        if self.app.account("mail").is_ok_and(|a| a.lent)
            && let Some(click) = self.click.take()
        {
            assert!(self.app.request_body(click), "the click was not queued");
        }
        Some(step(self.app))
    }

    fn answered(&mut self) {
        self.lent_when_answered = self.app.account("mail").ok().map(|a| a.lent);
    }
}

/// #258, D-122 as amended — a body asked for while a sync has the account is queued
/// behind it, and **the sync serves it between two of its steps**, through the adapter it
/// already has: answered before the walk ends, with the account still lent to the walk,
/// and nothing else having borrowed it.
#[test]
fn a_body_asked_for_during_a_sync_is_served_by_the_sync_between_its_steps() {
    let mut app = App::new();
    let id = a_synced_message(&mut app);
    let mut held = Clicking {
        app: &mut app,
        click: Some(document(7, id)),
        lent_when_answered: None,
    };
    App::sync_held(&mut held, "mail", 5).expect("synced");
    assert!(held.click.is_none(), "the sync never had the account out");
    assert_eq!(
        held.lent_when_answered,
        Some(true),
        "the body was not answered while the sync still had the account"
    );
    let answered = app.take_answered();
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0].ticket, 7);
    assert!(matches!(answered[0].result, Ok(Answer::Document(_))));
    assert!(!app.bodies_pending());
    let account = app.account("mail").expect("open");
    assert!(!account.lent && account.adapter.is_some());
}

/// With nobody holding the account, the worker borrows it for the request alone and gives
/// it back; with somebody else holding it, the request waits for them.
#[test]
fn a_request_borrows_a_free_account_and_waits_for_a_lent_one() {
    let mut app = App::new();
    let id = a_synced_message(&mut app);

    let account = app.account("mail").expect("open");
    account.lent = true;
    let adapter = account.adapter.take();
    assert!(app.request_body(document(1, id)));
    assert_eq!(App::serve_bodies_held(&mut app, None), 0);
    assert!(
        app.bodies_pending(),
        "a request for a lent account was dropped"
    );

    let account = app.account("mail").expect("open");
    account.adapter = adapter;
    account.lent = false;
    assert_eq!(App::serve_bodies_held(&mut app, None), 1);
    assert!(matches!(
        app.take_answered()[0].result,
        Ok(Answer::Document(_))
    ));
    let account = app.account("mail").expect("open");
    assert!(
        !account.lent && account.adapter.is_some(),
        "the borrow was not given back"
    );

    // A newer request withdraws a waiting one, which is answered rather than lost. A source,
    // because the body is cached now and would not wait for the account.
    let account = app.account("mail").expect("open");
    account.lent = true;
    let adapter = account.adapter.take();
    assert!(app.request_body(Request {
        ticket: 2,
        message: id,
        kind: Kind::Source,
    }));
    assert!(app.withdraw_body(2));
    assert!(!app.bodies_pending());
    assert!(matches!(
        app.take_answered()[0].result,
        Err(Failure::Failed(_))
    ));
    let account = app.account("mail").expect("open");
    account.adapter = adapter;
    account.lent = false;
}

/// #262 — a save is queued like a body: it returns at once, is served by the worker with
/// the account borrowed for it alone, and writes exactly the path its plan showed, with
/// the application let go of across both the fetch and the write. A second request for a
/// plan already written finds the file there and overwrites nothing.
#[test]
fn a_save_is_queued_and_written_off_the_hold() {
    /// Removed on success and on panic alike — #137.
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    // The oldest message of the corpus is the one with an attachment recorded.
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    let id = listed.last().expect("the corpus has a message").0;
    let attachment = app
        .attachments(id)
        .expect("listed")
        .into_iter()
        .next()
        .expect("the oldest message carries an attachment");
    let part = &attachment.part;
    let directory = Scratch(std::env::temp_dir().join(format!(
        "sift-body-save-{}-{}",
        std::process::id(),
        id.as_u128()
    )));
    let directory = &directory.0;
    std::fs::create_dir_all(directory).expect("scratch");
    let plan = app
        .plan_attachment_save(id, part, directory)
        .expect("planned");
    let path = plan.final_path.clone();

    assert!(app.request_save(1, plan.clone()), "the save was not queued");
    assert!(!path.exists(), "asking wrote before anything served it");
    assert_eq!(App::serve_bodies_held(&mut app, None), 1);
    let answered = app.take_answered();
    assert!(
        matches!(answered[0].result, Ok(Answer::Saved { .. })),
        "{:?}",
        answered[0].result
    );
    assert!(path.exists(), "the shown path was not written");
    let account = app.account("mail").expect("open");
    assert!(!account.lent && account.adapter.is_some());

    assert!(app.request_save(2, plan));
    App::serve_bodies_held(&mut app, None);
    assert!(
        matches!(app.take_answered()[0].result, Err(Failure::Failed(_))),
        "a second write of one plan overwrote the first"
    );
}
