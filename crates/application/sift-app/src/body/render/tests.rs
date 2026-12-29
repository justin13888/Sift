//! What may happen while a render is being made, and what is left when it is given up (#492).

use super::*;
use crate::body::Answered;
use crate::body_cache;
use sift_mime::select::PartDescriptor;

/// Two synced messages from the recorded corpus, in an account called `mail`.
fn messages(app: &mut App) -> (LocalId, LocalId) {
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    (listed[0].0, listed[1].0)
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

/// `message` in the cache, with what a fetch of it brought, and no document open.
fn cache(app: &mut App, message: LocalId) {
    let opened = app.open_document(message, false, false).expect("opened");
    assert!(app.close_document(&opened.token));
}

/// A hold that lets somebody at the application just as a render begins with it let go of.
struct Meanwhile<'a, F> {
    app: &'a mut App,
    then: Option<F>,
}

impl<F: FnOnce(&mut App)> Locked for Meanwhile<'_, F> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        Some(step(self.app))
    }

    fn let_go(&mut self) {
        if let Some(then) = self.then.take() {
            then(self.app);
        }
    }
}

/// Serve everything, with `then` done to the application inside the first render.
fn serve_with(app: &mut App, then: impl FnOnce(&mut App)) -> Vec<Answered> {
    let mut held = Meanwhile {
        app,
        then: Some(then),
    };
    App::serve_bodies_held(&mut held, None);
    assert!(held.then.is_none(), "nothing was rendered");
    app.take_answered()
}

fn is_document(answered: &Answered) -> bool {
    matches!(answered.result, Ok(Answer::Document(_)))
}

/// D-158's *latest wins*, for a document: the older request is answered once, as failed; its
/// render registers no token; and the open message did not move for it.
#[test]
fn a_render_superseded_while_it_is_made_leaves_nothing_behind() {
    let mut app = App::new();
    let (older, newer) = messages(&mut app);
    cache(&mut app, older);
    cache(&mut app, newer);
    app.open_message = Some(newer);

    assert!(app.request_body(document(1, older)));
    let answered = serve_with(&mut app, |app| {
        assert!(app.withdraw_body(1), "a render cannot be superseded");
        assert!(app.request_body(document(2, newer)));
    });

    let tickets: Vec<u64> = answered.iter().map(|a| a.ticket).collect();
    assert_eq!(tickets, [1, 2], "each is answered once");
    assert!(answered[0].result.is_err() && is_document(&answered[1]));
    assert_eq!(
        app.resources.live_documents(),
        1,
        "a dropped render's token"
    );
    assert_eq!(app.open_message, Some(newer));
    assert!(app.bodies.out.is_empty() && !app.bodies_pending());
}

/// FR-8 — *once* ends as another message is asked for, whether or not it is ever drawn: going
/// back before it was loads the first one's images only when asked again.
#[test]
fn once_ends_as_soon_as_another_message_is_asked_for() {
    let mut app = App::new();
    let (first, other) = messages(&mut app);
    cache(&mut app, first);
    app.allow_remote_content_once(first);

    // The same message again, as a change of appearance asks for it, keeps it.
    assert!(app.request_body(document(1, first)));
    assert_eq!(app.allowed_once_message, Some(first));

    assert!(app.request_body(document(2, other)));
    assert!(app.withdraw_body(2));
    assert!(app.request_body(document(3, first)));
    App::serve_renders_held(&mut app);
    let answered = app.take_answered();
    assert!(answered.iter().any(|a| a.ticket == 3 && is_document(a)));
    assert_eq!(app.allowed_once_message, None, "it outlived the choice");
}

/// A hold whose renders are somebody else's, as the first worker's is.
struct NotHere<'a>(&'a mut App);

impl Locked for NotHere<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        Some(step(self.0))
    }

    fn renders_elsewhere(&mut self) -> bool {
        true
    }
}

/// D-122 — choosing another message, or a shed, writes nothing on the shell's loop of a body
/// that had come for the document it gives up: whoever renders writes it.
#[test]
fn a_body_that_waited_for_its_render_is_written_by_whoever_renders() {
    use sift_foundation::shell_loop;
    let give_up: [fn(&mut App); 2] = [
        |app| assert!(app.withdraw_body(1)),
        |app| {
            app.memory_pressure(sift_governor::Pressure::Critical);
        },
    ];
    for give_up in give_up {
        let mut app = App::new();
        let (message, _) = messages(&mut app);
        assert!(app.ask_drawing(document(1, message)));
        assert_eq!(App::serve_bodies_held(&mut NotHere(&mut app), None), 1);
        assert!(app.renders_pending() && !app.bodies_answered());

        shell_loop::enter();
        give_up(&mut app);
        shell_loop::leave();
        assert_eq!(app.take_answered().len(), 1, "answered once");
        assert_eq!(app.body_cache_report().entries, 0, "written on the loop");
        assert!(app.renders_pending(), "nobody is to write it");

        App::serve_renders_held(&mut app);
        assert!(!app.bodies_answered() && !app.renders_pending());
        let id = app.account("mail").expect("open").id;
        assert!(app.prefetch_cached(id, message), "it was thrown away");
    }
}

/// A body a provider sent for a message nobody is waiting for any more is kept, as one fetched
/// ahead is: not opened, and opened later with nothing asked.
#[test]
fn a_fetched_body_whose_reader_moved_on_is_kept_unopened() {
    let mut app = App::new();
    let (message, _) = messages(&mut app);
    assert!(app.request_body(document(1, message)));
    let answered = serve_with(&mut app, |app| assert!(app.withdraw_body(1)));
    assert_eq!(answered.len(), 1);
    assert_eq!(app.resources.live_documents(), 0);

    let store = &app.account("mail").expect("open").store.store;
    let opened: i64 = store
        .query_row(
            "SELECT opened_millis FROM body_cache WHERE message_id = ?1",
            [message.to_bytes().to_vec()],
            |r| r.get(0),
        )
        .expect("the body was thrown away");
    assert_eq!(opened, 0, "it says somebody opened it");
    assert!(!app.ask_drawing(document(2, message)), "it is asked again");
    assert!(is_document(&app.take_answered()[0]));
}

/// D-122 — an account removed while a render of its message is made has nothing written for it,
/// and an account added since under its label is not it.
#[test]
fn an_account_removed_while_its_message_is_rendered_has_nothing_written() {
    let mut app = App::new();
    let (message, _) = messages(&mut app);
    assert!(app.request_body(document(1, message)));
    let answered = serve_with(&mut app, |app| {
        app.forget_account("mail").expect("removed");
        app.add_replayed_account("mail").expect("added again");
    });
    assert_eq!(answered.len(), 1);
    assert!(answered[0].result.is_err());
    assert_eq!(app.resources.live_documents(), 0);
    let store = &app.account("mail").expect("open").store.store;
    assert_eq!(body_cache::live(store), (0, 0));
}

/// D-92 — a shed that destroys the views cancels the renders for them, and one asked for
/// afterwards is made.
#[test]
fn a_climb_that_destroys_the_views_gives_up_their_documents() {
    let mut app = App::new();
    let (message, other) = messages(&mut app);
    cache(&mut app, message);
    assert!(app.request_body(document(1, message)));
    assert!(app.request_body(document(2, other)));
    let answered = serve_with(&mut app, |app| {
        app.memory_pressure(sift_governor::Pressure::Critical);
        assert!(app.tier() >= sift_governor::Tier::L2);
    });
    assert_eq!(answered.len(), 2);
    assert!(answered.iter().all(|a| a.result.is_err()), "{answered:?}");
    assert_eq!(app.resources.live_documents(), 0);

    app.ask_drawing(document(3, message));
    assert!(is_document(&app.take_answered()[0]));
}

/// An entry that lacks the part the body needs is a miss: a provider is asked, once.
#[test]
fn a_cached_entry_without_its_body_is_fetched() {
    let mut app = App::new();
    let (message, _) = messages(&mut app);
    let entry = body_cache::Body {
        structure: vec![PartDescriptor {
            id: "gone".to_owned(),
            media_type: "text/html".to_owned(),
            filename: None,
            size: 9,
        }],
        parts: Vec::new(),
        invitation: None,
    };
    app.cache_body(message, &entry).expect("cached");
    let misses = app.body_cache_report().misses;
    assert!(app.ask_drawing(document(1, message)), "nobody was asked");
    assert!(!app.bodies_answered(), "answered from a fallback");
    assert_eq!(app.body_cache_report().misses, misses + 1);
    assert_eq!(App::serve_bodies_held(&mut app, None), 1);
    assert!(is_document(&app.take_answered()[0]));
}

/// A body that arrives by a fetch nobody asked for answers the document waiting to ask for it,
/// which then asks nobody: the account is lent to a job the whole time.
#[test]
fn a_body_that_arrives_meanwhile_is_not_fetched_again() {
    let mut app = App::new();
    let (message, _) = messages(&mut app);
    let account = app.account("mail").expect("open");
    account.lent = true;
    let (id, adapter) = (account.id, account.adapter.take());
    assert!(app.ask_drawing(document(1, message)));

    let entry = body_cache::Body {
        structure: vec![PartDescriptor {
            id: "1".to_owned(),
            media_type: "text/plain".to_owned(),
            filename: None,
            size: 5,
        }],
        parts: vec![("1".to_owned(), b"hello".to_vec())],
        invitation: None,
    };
    app.keep_prefetched(id, message, &entry, None)
        .expect("kept");
    assert_eq!(App::serve_bodies_held(&mut app, None), 0);
    assert!(is_document(&app.take_answered()[0]));
    drop(adapter);
}
