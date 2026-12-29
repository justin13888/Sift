//! #492, D-122 — nobody waits for a message to be rendered: not the call that asks, not another
//! call, and not a body already here that a provider's round trip has nothing to do with.

use super::*;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// Stop every render as it begins, with nothing held: the receiver hears one begin, and the
/// sender lets it go on.
fn stopped_renders(app: *mut SiftApp) -> (Receiver<()>, Sender<()>) {
    let (beginning, begun) = channel();
    let (onward, waiting) = channel::<()>();
    let (beginning, waiting) = (
        std::sync::Mutex::new(beginning),
        std::sync::Mutex::new(waiting),
    );
    let layer = unsafe { layer(app) }.expect("a live layer");
    layer.before_render(move || {
        let _ = beginning.lock().expect("beginning").send(());
        // Bounded, and a gate that has been dropped is an open one.
        let _ = waiting
            .lock()
            .expect("waiting")
            .recv_timeout(Duration::from_secs(30));
    });
    (begun, onward)
}

/// A message whose body the cache holds, with no document open.
fn cached_message(app: *mut SiftApp) -> SiftId {
    let message = ordinary_message(app);
    let token = text(open(app, message).token);
    assert_eq!(
        unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
        SiftStatus::Ok
    );
    message
}

#[test]
fn another_call_takes_the_session_while_a_render_is_in_progress() {
    let app = start(run_inline, ignored_root());
    let message = cached_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (begun, onward) = stopped_renders(app);
    let heard: &'static Heard = Box::leak(Box::default());

    // The call that asks returns, on the shell's loop, with nothing rendered.
    let ticket = ask_document(app, message, 0, 0, heard);
    begun
        .recv_timeout(Duration::from_secs(10))
        .expect("the render never began");
    assert!(heard.take(ticket).is_none(), "answered inside the call");

    // And the session is free: taken with no wait at all, and by a gesture.
    assert!(
        layer.session.try_lock().is_ok(),
        "a render holds the session"
    );
    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let app = handle as *mut SiftApp;
            assert_eq!(
                unsafe { sift_select(app, &raw const message, 1) },
                SiftStatus::Ok
            );
        }),
        "a selection waited for a render"
    );

    onward.send(()).expect("the render is waiting");
    assert_eq!(heard.answer(app, ticket).status, SiftStatus::Ok);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_cached_body_is_answered_while_its_account_is_inside_a_syncs_round_trip() {
    let app = start(run_inline, ignored_root());
    let message = cached_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (entering, release) = Gated::install(layer, "mail", &["delta"]);
    let name = "mail";
    assert_eq!(
        unsafe { sift_sync_account(app, name.as_ptr(), name.len()) },
        SiftStatus::Ok
    );
    entered(&entering, "delta");

    // Not `settle`: the first lane is inside the provider, and stays there until this has been
    // answered.
    let answers: &'static (std::sync::Mutex<Vec<SiftStatus>>, std::sync::Condvar) =
        Box::leak(Box::default());
    extern "C" fn told(
        context: *mut c_void,
        _: u64,
        status: SiftStatus,
        _: u64,
        _: *const SiftDocument<'_>,
    ) {
        // SAFETY: leaked, so it outlives the layer.
        let (heard, any) =
            unsafe { &*context.cast::<(std::sync::Mutex<Vec<SiftStatus>>, std::sync::Condvar)>() };
        heard.lock().expect("heard").push(status);
        any.notify_all();
    }
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_document(
                app,
                message,
                0,
                0,
                told,
                core::ptr::from_ref(answers).cast_mut().cast(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    let heard = answers.0.lock().expect("heard");
    let (heard, _) = answers
        .1
        .wait_timeout_while(heard, Duration::from_secs(10), |heard| heard.is_empty())
        .expect("heard");
    assert_eq!(
        *heard,
        [SiftStatus::Ok],
        "a body already here waited for a provider"
    );
    drop(heard);

    drop(release);
    settle(app);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn the_newest_of_several_requests_is_the_only_document_left() {
    let app = start(run_inline, ignored_root());
    let message = cached_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (begun, onward) = stopped_renders(app);
    let heard: &'static Heard = Box::leak(Box::default());

    let first = ask_document(app, message, 0, 0, heard);
    begun
        .recv_timeout(Duration::from_secs(10))
        .expect("the render never began");
    // Asked for while the first is being made, and again before that one begins.
    let second = ask_document(app, message, 1, 0, heard);
    let third = ask_document(app, message, 0, 0, heard);
    for older in [first, second] {
        assert_eq!(
            heard.take(older).expect("superseded and answered").status,
            SiftStatus::Failed
        );
    }
    drop(onward);
    assert_eq!(heard.answer(app, third).status, SiftStatus::Ok);
    assert_eq!(heard.count(), 0, "something was answered twice");
    assert_eq!(layer.open_documents(), 1);
    assert_eq!(
        layer
            .session
            .lock()
            .expect("session")
            .app()
            .resources
            .live_documents(),
        1,
        "a superseded render's token is live"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// D-122 — a reader who moves on from a message whose body has just come waits for no write of
/// that body: the call withdraws the document, on the loop, and the render lane keeps the body.
/// A write made on the loop fails the call that made it.
#[test]
fn choosing_another_message_writes_no_body_on_the_loop() {
    let app = start(run_inline, ignored_root());
    let ends = synced_ends(app);
    let (cached, fetched) = (
        SiftId::from_u128(ends.newest),
        SiftId::from_u128(ends.oldest),
    );
    let token = text(open(app, cached).token);
    assert_eq!(
        unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
        SiftStatus::Ok
    );
    let layer = unsafe { layer(app) }.expect("a live layer");
    let kept = move || {
        let session = layer.session.lock().expect("session");
        session.app().body_cache_report().entries
    };
    let (identity, adapter) = {
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account("mail").expect("open");
        open.lent = true;
        (open.id, open.adapter.take().expect("an adapter"))
    };

    // The render lane is with another reader's message when the body comes.
    let reader: &'static Heard = Box::leak(Box::default());
    let another: &'static Heard = Box::leak(Box::default());
    let older = ask_document(app, fetched, 0, 0, reader);
    settle(app);
    let (begun, onward) = stopped_renders(app);
    let others = ask_document(app, cached, 0, 0, another);
    begun
        .recv_timeout(Duration::from_secs(10))
        .expect("the render never began");
    let adapter = as_a_job(move || {
        let lent = Some((identity, adapter.as_ref()));
        assert_eq!(sift_app::App::serve_bodies_held(&mut layer.held(), lent), 1);
        adapter
    });

    let newer = ask_document(app, cached, 0, 0, reader);
    assert_eq!(kept(), 1, "written by the call");
    drop(onward);
    settle(app);
    assert_eq!(kept(), 2, "the body was thrown away");
    assert_eq!(
        heard_status(reader, older),
        SiftStatus::Failed,
        "the message left was drawn"
    );
    assert_eq!(heard_status(reader, newer), SiftStatus::Ok);
    assert_eq!(heard_status(another, others), SiftStatus::Ok);

    {
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account("mail").expect("open");
        open.adapter = Some(adapter);
        open.lent = false;
    }
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

fn heard_status(heard: &'static Heard, ticket: u64) -> SiftStatus {
    heard.take(ticket).expect("answered").status
}

/// D-73, L-62 — the message beside the one being read is fetched with nobody waiting for it and
/// nothing of an open done, after what a person asked for, and the open that follows asks its
/// provider for nothing.
#[test]
fn a_neighbour_is_fetched_after_the_open_and_is_here_when_it_is_opened() {
    let app = start(run_inline, ignored_root());
    let ends = synced_ends(app);
    let (chosen, beside) = (
        SiftId::from_u128(ends.newest),
        SiftId::from_u128(ends.oldest),
    );
    let layer = unsafe { layer(app) }.expect("a live layer");
    let (entering, release) = Gated::install(layer, "mail", &["fetch_part"]);
    let state = move || {
        let mut session = layer.session.lock().expect("session");
        let app = session.app_mut();
        app.set_network_tier(sift_net::tier::Tier::Unrestricted);
        let read: i64 = app
            .account("mail")
            .expect("open")
            .store
            .store
            .query_row("SELECT coalesce(sum(flags), 0) FROM message", [], |r| {
                r.get(0)
            })
            .expect("flags");
        (
            app.body_cache_report().entries,
            app.resources.live_documents(),
            read,
        )
    };
    let (_, _, read) = state();

    let heard: &'static Heard = Box::leak(Box::default());
    let ticket = ask_document(app, chosen, 0, 0, heard);
    entered(&entering, "fetch_part");
    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let app = handle as *mut SiftApp;
            assert_eq!(
                unsafe { sift_fetch_ahead(app, &raw const beside, 1) },
                SiftStatus::Ok
            );
        }),
        "naming a neighbour waited for the open's round trip"
    );
    release.send(()).expect("the open is waiting");
    // Only once the open has what it asked for does the other one begin.
    entered(&entering, "fetch_part");
    assert_eq!(state().0, 1, "the neighbour went ahead of the open");
    drop(release);
    assert_eq!(heard.answer(app, ticket).status, SiftStatus::Ok);
    settle(app);
    assert_eq!(
        state(),
        (2, 1, read),
        "a neighbour nobody opened is a document, or read, or was not kept"
    );

    let ticket = ask_document(app, beside, 0, 0, heard);
    assert_eq!(heard.answer(app, ticket).status, SiftStatus::Ok);
    assert!(
        entering.try_recv().is_err(),
        "the open asked its provider again"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A newsletter of about `bytes`: a sheet of its own, and every cell styled in place again.
fn newsletter(bytes: usize) -> String {
    let rules: String = (0..60)
        .map(|n| format!(".b{n}{{color:#333}}td.c{n},td a.c{n}{{color:#1a73e8}}"))
        .collect();
    let row = "<tr><td style=\"padding:10px;background-color:#ffffff;color:#333333;\
               font-family:Arial,sans-serif\"><h2>Offer</h2><p>Some <b>text</b> about it.</p>\
               <a href=\"https://example.test/\" style=\"color:#1a73e8\">Read more</a>\
               <img src=\"https://example.test/i.png\" width=\"40\"></td></tr>";
    let rows = row.repeat(bytes / row.len());
    format!("<style>{rules}</style><table style=\"background-color:#f4f4f4\">{rows}</table>")
}

/// What #492 records: how long a cached body takes from the request to its answer, how long the
/// call that asks takes, and the longest any other call waits for the session meanwhile. The
/// engine's own paint comes after all three.
#[test]
#[ignore = "a measurement: cargo test --release -p sift-abi --lib -- --ignored a_cached_message --nocapture"]
#[allow(clippy::print_stdout)]
fn what_opening_a_cached_message_costs() {
    use sift_provider::adapter::PartDescriptor;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    const ROUNDS: usize = 40;
    let millis = |from: Instant| from.elapsed().as_secs_f64() * 1e3;
    let app = start(run_inline, ignored_root());
    let message = cached_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let heard: &'static Heard = Box::leak(Box::default());
    println!(
        "body | transform | call, p95 | answer, median | answer, p95 | \
         longest wait of an open, median | longest wait of all"
    );
    // The larger is most of L-7's nodes.
    for (name, bytes) in [("190 KB", 190_000), ("3 MB", 3_000_000)] {
        let html = newsletter(bytes).into_bytes();
        let body = sift_app::body_cache::Body {
            structure: vec![PartDescriptor {
                id: "1".to_owned(),
                media_type: "text/html".to_owned(),
                filename: None,
                size: html.len() as u64,
            }],
            parts: vec![("1".to_owned(), html)],
            invitation: None,
        };
        {
            let mut session = layer.session.lock().expect("session");
            let account = session.app_mut().account("mail").expect("open");
            let id = sift_foundation::identity::LocalId::from_u128(message.to_u128());
            sift_app::body_cache::put(&account.store.store, id, &body, 1).expect("cached");
        }
        for dark in [0, 1] {
            let (mut calls, mut answers) = (Vec::new(), Vec::new());
            let mut waits = Vec::new();
            for _ in 0..ROUNDS {
                let over = AtomicBool::new(false);
                let status = std::thread::scope(|scope| {
                    let waiting = scope.spawn(|| {
                        let mut longest = 0.0_f64;
                        while !over.load(Ordering::Relaxed) {
                            let asked = Instant::now();
                            drop(layer.session.lock().expect("session"));
                            longest = longest.max(millis(asked));
                            std::thread::yield_now();
                        }
                        longest
                    });
                    let asked = Instant::now();
                    let ticket = ask_document(app, message, dark, 0, heard);
                    calls.push(millis(asked));
                    let status = heard.answer(app, ticket).status;
                    answers.push(millis(asked));
                    over.store(true, Ordering::Relaxed);
                    waits.push(waiting.join().expect("the waiting thread"));
                    status
                });
                assert_eq!(status, SiftStatus::Ok);
            }
            for figures in [&mut calls, &mut answers, &mut waits] {
                figures.sort_by(f64::total_cmp);
            }
            let p95 = ROUNDS * 95 / 100 - 1;
            println!(
                "{name} | {} | {:.2} ms | {:.1} ms | {:.1} ms | {:.1} ms | {:.1} ms",
                if dark == 1 { "dark" } else { "none" },
                calls[p95],
                answers[ROUNDS / 2],
                answers[p95],
                waits[ROUNDS / 2],
                waits[ROUNDS - 1],
            );
        }
    }
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
