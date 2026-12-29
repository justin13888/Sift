//! The running layer, held by this shell the way it holds it: no GTK, no C, no `unsafe`.
//!
//! What a Linux binary will do from its main loop, with a channel standing for the loop. It is
//! the proof that everything D-17 puts behind the boundary — the worker, the tickets, the hop —
//! is reachable by a shell that forbids unsafe code.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sift_layer::model::{AccountCondition, AccountId, LocalId, MessageRow};
use sift_layer::{AccountAnswer, FlushAnswer, Host, Init, Layer, run_scheduled};

/// How long the loop waits for a post, or for the layer to go, before the test has failed.
const DEADLINE: Duration = Duration::from_secs(30);

/// A shell with no windows: it posts what it is handed, and records nothing else.
#[derive(Debug)]
struct Loop(Mutex<Sender<u64>>);

impl Host for Loop {
    fn schedule(&self, ticket: u64) {
        // The loop may be gone, at the end of a test. A post to it is then a post nobody runs.
        let _ = self.0.lock().expect("the loop").send(ticket);
    }
    fn arm_timer(&self, _: u64, _: Duration, _: Duration) {}
    fn destroy_every_window(&self) {}
    fn reauthentication_needed(&self, _: AccountId) {}
    fn bundle_replaced(&self) {}
    fn notification_activated(&self, _: AccountId, _: LocalId) {}
    fn account_condition_changed(&self, _: AccountId, _: AccountCondition) {}
    fn authorization_callback(&self, _: &str) {}
    fn new_mail(&self, _: AccountId, _: u32, _: Option<&MessageRow>) {}
    fn account_returned(&self, _: AccountId) {}
    fn reconciliation_notice(&self, _: AccountId, _: &str, _: u64) {}
    fn destroy_every_body_view(&self) {}
    fn gesture_progressed(&self, _: &sift_layer::GestureProgress) {}
}

/// Run the loop until `answer` holds something, and take it.
fn turn_until<T>(posts: &Receiver<u64>, answer: &Mutex<Option<T>>) -> T {
    loop {
        if let Some(answered) = answer.lock().expect("the answer").take() {
            return answered;
        }
        run_scheduled(posts.recv_timeout(DEADLINE).expect("a post, in time"));
    }
}

/// Where an answer lands, and the half of it the layer is given.
fn slot<T: Send + 'static>() -> (Arc<Mutex<Option<T>>>, impl Fn(T) + Send + Sync + 'static) {
    let held = Arc::new(Mutex::new(None));
    let given = Arc::clone(&held);
    (held, move |answer| {
        *given.lock().expect("the answer") = Some(answer);
    })
}

/// Quit, and wait until the layer has been dropped.
///
/// The quit waits for no job (D-70), so one still running can be the last to hold the layer, and
/// a process that ended first would leave the layer's scratch directory behind (#472). The layer
/// drops its host after its session, whose directory that is, so the loop's channel closes only
/// once the directory is gone.
///
/// No test fails every time without this wait: only #137's check for leftovers can notice, and
/// only in the runs that lose the race. What is proved every time is the drop order it relies
/// on, by `sift-layer`'s own test of a read as the layer's last holder.
fn quit(layer: Arc<Layer>, posts: &Receiver<u64>) {
    layer.shut_down();
    drop(layer);
    let deadline = Instant::now() + DEADLINE;
    loop {
        match posts.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            // Posted before the quit, which discarded what it was for.
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                panic!("a job still held the layer {DEADLINE:?} after the quit")
            }
        }
    }
}

#[test]
fn an_archive_is_flushed_through_the_safe_surface_alone() {
    let (sender, posts) = channel();
    let layer = Layer::start(
        Box::new(Loop(Mutex::new(sender))),
        Init {
            // Named because every shell must, and never touched: an ephemeral layer opens a
            // scratch container of its own, which is empty, and no credential store.
            container_root: "/nonexistent/sift-gtk-ignored-container".to_owned(),
            ephemeral: true,
            ..Init::default()
        },
    )
    .expect("the layer starts");

    let (opened, open) = slot();
    layer
        .request_open(move |_, answer| open(answer))
        .expect("the open is asked for");
    assert_eq!(turn_until(&posts, &opened), AccountAnswer::Done(None));
    assert_eq!(layer.account_count(), 0, "the container was not empty");

    let account = layer
        .add_replayed_account("mail")
        .expect("a replayed account");
    layer.sync_account("mail").expect("it syncs");

    let (window, deliver) = slot();
    layer
        .observe_messages(Some(account), None, 1, move |_, _, rows| {
            // The window starts empty, and its first delivery may say so.
            if let Some(row) = rows.first() {
                deliver(row.id);
            }
        })
        .expect("the list is observed");
    let message = turn_until(&posts, &window);

    layer
        .set_writes_enabled("mail", true)
        .expect("writes are turned on");
    layer.select(vec![message], false).expect("it is selected");
    let done = layer
        .invoke("message.archive", None, false)
        .expect("the archive is taken");
    assert!(done.mutated);
    assert_eq!(done.enqueued, 1);

    let (flushed, flush) = slot();
    let asked = layer
        .request_flush("mail", move |ticket, answer| flush((ticket, answer)))
        .expect("the flush is asked for");
    let (ticket, answer) = turn_until(&posts, &flushed);
    assert_eq!(ticket, asked, "another flush's answer");
    let FlushAnswer::Flushed(did) = answer else {
        panic!("the flush did not run: {answer:?}");
    };
    assert!(did.authorized);
    assert_eq!(did.issued, 1, "the archive was not sent: {did:?}");

    quit(layer, &posts);
}
