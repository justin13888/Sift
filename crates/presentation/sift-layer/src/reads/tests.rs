//! D-152's lane: nothing it reads is read on the shell's loop, and nothing it reads makes the
//! loop wait for more than a step.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use sift_foundation::condition::AccountCondition;
use sift_foundation::identity::LocalId;
use sift_foundation::shell_loop;

use super::*;
use crate::Init;

pub(crate) const BOUND: Duration = Duration::from_secs(30);

/// A shell whose loop the test turns, on the test's own thread.
#[derive(Clone, Default)]
pub(crate) struct Loop {
    posted: Arc<Mutex<Vec<u64>>>,
    /// Every report of a long gesture, in order (D-156).
    pub(crate) gestures: Arc<Mutex<Vec<crate::GestureProgress>>>,
    /// Only in the layer's copy, so that it goes when the layer lets go of its host.
    _going: Option<Arc<Going>>,
}

/// Says, as the layer drops its host, whether `directory` is still there, and on which thread.
struct Going {
    directory: Arc<OnceLock<PathBuf>>,
    told: Sender<(bool, Option<String>)>,
}

impl Drop for Going {
    fn drop(&mut self) {
        let there = self.directory.get().is_none_or(|d| d.exists());
        let thread = std::thread::current().name().map(str::to_owned);
        let _ = self.told.send((there, thread));
    }
}

impl Loop {
    pub(crate) fn turn(&self) -> bool {
        let tickets = std::mem::take(&mut *self.posted.lock().expect("scheduled"));
        let any = !tickets.is_empty();
        for ticket in tickets {
            crate::run_scheduled(ticket);
        }
        any
    }

    /// Turn until every lane is idle and nothing is left to run.
    pub(crate) fn settle(&self, layer: &Layer) {
        loop {
            for lane in [&layer.worker, &layer.account_worker, &layer.reads_worker] {
                assert!(lane.get().expect("a lane").wait_idle(BOUND), "a lane hung");
            }
            if !self.turn() {
                return;
            }
        }
    }
}

impl crate::Host for Loop {
    fn schedule(&self, ticket: u64) {
        self.posted.lock().expect("scheduled").push(ticket);
    }
    fn arm_timer(&self, _: u64, _: Duration, _: Duration) {}
    fn destroy_every_window(&self) {}
    fn reauthentication_needed(&self, _: AccountId) {}
    fn bundle_replaced(&self) {}
    fn notification_activated(&self, _: AccountId, _: LocalId) {}
    fn account_condition_changed(&self, _: AccountId, _: AccountCondition) {}
    fn authorization_callback(&self, _: &str) {}
    fn new_mail(&self, _: AccountId, _: u32, _: Option<&crate::model::MessageRow>) {}
    fn account_returned(&self, _: AccountId) {}
    fn reconciliation_notice(&self, _: AccountId, _: &str, _: u64) {}
    fn destroy_every_body_view(&self) {}
    fn gesture_progressed(&self, progress: &crate::GestureProgress) {
        assert!(shell_loop::is_current(), "told off the shell's loop");
        self.gestures.lock().expect("gestures").push(*progress);
    }
}

/// A layer over one synchronized account.
pub(crate) fn started() -> (Arc<Layer>, Loop, AccountId) {
    started_with(None)
}

fn started_with(going: Option<Arc<Going>>) -> (Arc<Layer>, Loop, AccountId) {
    let shell = Loop::default();
    let layer = Layer::start(
        Box::new(Loop {
            _going: going,
            ..shell.clone()
        }),
        Init {
            container_root: "/nonexistent/sift-layer-ignored-container".to_owned(),
            ephemeral: true,
            ..Init::default()
        },
    )
    .expect("a layer");
    let account = layer.add_replayed_account("mail").expect("added");
    layer.sync_account("mail").expect("asked");
    shell.settle(&layer);
    (layer, shell, account)
}

/// Stops the lane before each of its steps, with nothing held, until the test lets it on.
pub(crate) struct Gate {
    arrived: Receiver<()>,
    onward: Sender<()>,
}

impl Gate {
    pub(crate) fn on(layer: &Layer) -> Self {
        let (arriving, arrived) = channel();
        let (onward, waiting) = channel::<()>();
        let (arriving, waiting) = (Mutex::new(arriving), Mutex::new(waiting));
        *layer.between_reads.lock().expect("between") = Some(Arc::new(move || {
            let _ = arriving.lock().expect("arriving").send(());
            // A gate that has been dropped is an open one.
            let _ = waiting.lock().expect("waiting").recv_timeout(BOUND);
        }));
        Self { arrived, onward }
    }

    /// The lane is stopped before a step.
    pub(crate) fn wait(&self) {
        self.arrived
            .recv_timeout(BOUND)
            .expect("the lane never took a step");
    }

    /// Let it take one step, and wait for nothing.
    pub(crate) fn onward(&self) {
        self.onward.send(()).expect("the lane");
    }

    /// Whether it is stopped again `within` that long, rather than out of steps to take.
    pub(crate) fn arrives(&self, within: Duration) -> bool {
        self.arrived.recv_timeout(within).is_ok()
    }

    /// Let it take `steps`, and wait until it is stopped again.
    pub(crate) fn step(&self, steps: usize) {
        for _ in 0..steps {
            self.onward.send(()).expect("the lane");
            self.wait();
        }
    }
}

pub(crate) type Windows = Arc<Mutex<Vec<usize>>>;

pub(crate) fn observed(layer: &Layer, account: Option<AccountId>) -> (ObservationId, Windows) {
    let windows = Windows::default();
    let drawn = windows.clone();
    let id = layer
        .observe_messages(account, None, 50, move |_, _, window| {
            assert!(shell_loop::is_current(), "delivered off the shell's loop");
            drawn.lock().expect("windows").push(window.len());
        })
        .expect("observing");
    (id, windows)
}

type Answers = Arc<Mutex<Vec<(u64, CountAnswer)>>>;

fn answering(answers: &Answers) -> impl FnOnce(u64, CountAnswer) + Send + 'static {
    let answers = answers.clone();
    move |ticket, answer| {
        assert!(shell_loop::is_current(), "answered off the shell's loop");
        answers.lock().expect("answers").push((ticket, answer));
    }
}

#[test]
fn every_list_and_count_is_read_off_the_shells_loop_and_handed_over_on_it() {
    let (layer, shell, account) = started();
    let threads: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let seen = threads.clone();
    *layer.between_reads.lock().expect("between") = Some(Arc::new(move || {
        assert!(!shell_loop::is_current(), "a read on the shell's loop");
        seen.lock()
            .expect("threads")
            .push(std::thread::current().name().map(str::to_owned));
    }));

    assert_eq!(layer.folders(account), None, "listed before it was read");
    assert_eq!(layer.account_tag_tree(account), None);
    assert_eq!(layer.account_tags(account), None);
    let (_, windows) = observed(&layer, None);
    let answers = Answers::default();
    layer.request_counts(answering(&answers)).expect("asked");
    layer
        .request_saved_search_counts(answering(&answers))
        .expect("asked");
    shell.settle(&layer);

    assert!(*windows.lock().expect("windows").last().expect("drawn") > 0);
    assert_eq!(
        *answers.lock().expect("answers"),
        [(1, CountAnswer::Read), (2, CountAnswer::Read)]
    );
    let folders = layer.folders(account).expect("listed");
    assert!(folders.iter().any(|f| f.unread > 0), "{folders:?}");
    assert!(layer.account_tag_tree(account).is_some());
    assert!(layer.account_tags(account).is_some());
    let threads = threads.lock().expect("threads");
    assert!(threads.len() > 5);
    assert!(
        threads.iter().all(|t| t.as_deref() == Some("sift-reads")),
        "{threads:?}"
    );
    layer.shut_down();
}

/// The guard behind the test above: a read somebody moves back onto the loop fails whatever
/// test reaches it, rather than freezing a window nobody is watching.
#[test]
#[cfg(debug_assertions)]
fn each_of_these_reads_refuses_the_shells_loop() {
    let (layer, _shell, _) = started();
    let refused = |what: &str, read: &dyn Fn(&mut Session)| {
        let mut session = layer.session.lock().expect("session");
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&mut session)));
        assert!(caught.is_err(), "{what} was read on the shell's loop");
    };
    assert!(shell_loop::is_current());
    refused("the folder counts", &|s| {
        let _ = sift_app::folder::folders(s.app_mut().account("mail").expect("open"));
    });
    refused("a message list", &|s| {
        let _ = sift_app::rows::message_rows(s.app_mut().account("mail").expect("open"), 5);
    });
    refused("a tag tree", &|s| {
        let _ = s.account_tag_tree("mail");
    });
    refused("an account's tags", &|s| {
        let _ = s.account_tags("mail");
    });
    refused("a smart folder's count", &|s| {
        let saved = Saved {
            id: 1,
            name: "Unread".to_owned(),
            query: "is:unread".to_owned(),
            account: None,
            folder: None,
        };
        let _ = s.app().saved_search_count(&saved);
    });
    refused("a search", &|s| {
        let _ = s.app().begin_search("is:unread", None, None, None, 5);
    });
    refused("an observed window", &|s| {
        s.observe(sift_session::Watching::Messages {
            account: None,
            folder: None,
            limit: 5,
        });
        let _ = s.poll();
    });
    layer.shut_down();
}

#[test]
fn a_cancel_during_a_read_delivers_nothing() {
    let (layer, shell, account) = started();
    let gate = Gate::on(&layer);
    let (id, windows) = observed(&layer, Some(account));
    shell.turn();
    gate.wait();
    // Past what is observed and the start of its read.
    gate.step(2);
    layer.cancel_observation(id).expect("cancelled");
    drop(gate);
    shell.settle(&layer);
    assert!(windows.lock().expect("windows").is_empty());

    // And one already computed, whose hop the loop has not turned to.
    let (id, windows) = observed(&layer, Some(account));
    shell.turn();
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    layer.cancel_observation(id).expect("cancelled");
    assert!(layer.reads.lock().expect("reads").windows.is_empty());
    shell.settle(&layer);
    assert!(windows.lock().expect("windows").is_empty());
    layer.shut_down();
}

#[test]
fn a_call_from_the_shell_is_let_in_between_two_steps() {
    let (layer, shell, account) = started();
    let gate = Gate::on(&layer);
    let (_, windows) = observed(&layer, Some(account));
    shell.turn();
    gate.wait();
    for _ in 0..3 {
        // The read is under way and not finished, and the session is free.
        assert!(windows.lock().expect("windows").is_empty());
        let asked = Instant::now();
        assert_eq!(layer.account_count(), 1);
        assert!(
            asked.elapsed() < Duration::from_secs(5),
            "waited for a read"
        );
        gate.step(1);
    }
    drop(gate);
    shell.settle(&layer);
    assert_eq!(windows.lock().expect("windows").len(), 1);
    layer.shut_down();
}

#[test]
fn whoever_is_waiting_for_the_session_has_it_before_a_reads_next_step() {
    // A mutex is not a queue: without the turn, a lane that lets go and asks again at once
    // usually wins, and a long read would hold the loop off for its whole length.
    let (layer, _shell, _) = started();
    let order: Arc<Mutex<Vec<&str>>> = Arc::default();
    let held = layer.session.lock().expect("session");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _session = layer.locked().expect("session");
            order.lock().expect("order").push("the shell");
        });
        let waiting = Instant::now();
        while layer.turn_is_free() {
            assert!(waiting.elapsed() < BOUND, "nobody asked for the session");
            std::thread::yield_now();
        }
        scope.spawn(|| {
            layer.read_step(|_| order.lock().expect("order").push("the read"));
        });
        drop(held);
    });
    assert_eq!(*order.lock().expect("order"), ["the shell", "the read"]);
    layer.shut_down();
}

#[test]
fn an_account_removed_during_a_read_is_read_no_further() {
    let (layer, shell, account) = started();
    let gate = Gate::on(&layer);
    let (_, windows) = observed(&layer, None);
    let answers = Answers::default();
    layer.request_counts(answering(&answers)).expect("asked");
    gate.wait();
    // The list of accounts to count has been read, and the account is in it.
    gate.step(1);
    let removed: Arc<Mutex<Vec<crate::AccountAnswer>>> = Arc::default();
    let told = removed.clone();
    layer
        .request_forget_account(account, move |_, answer| {
            told.lock().expect("told").push(answer);
        })
        .expect("asked");
    assert!(layer.account_worker.get().expect("lane").wait_idle(BOUND));
    drop(gate);
    shell.settle(&layer);

    assert_eq!(
        *removed.lock().expect("removed"),
        [crate::AccountAnswer::Done(Some(account))]
    );
    assert_eq!(layer.folders(account), None, "listed after it was removed");
    assert_eq!(layer.account_tag_tree(account), None);
    // Nothing was ever drawn, or the last thing drawn was nothing.
    assert!(
        windows
            .lock()
            .expect("windows")
            .last()
            .is_none_or(|n| *n == 0)
    );
    assert_eq!(answers.lock().expect("answers").len(), 1);
    layer.shut_down();
}

#[test]
fn a_quit_during_a_read_waits_for_nothing_and_hears_nothing() {
    // D-70. The lane is stopped inside a read, so a quit that joined it would never return.
    let (layer, shell, account) = started();
    let gate = Gate::on(&layer);
    let (_, windows) = observed(&layer, Some(account));
    let answers = Answers::default();
    layer.request_counts(answering(&answers)).expect("asked");
    shell.turn();
    gate.wait();
    gate.step(1);
    let quitting = Instant::now();
    layer.shut_down();
    assert!(quitting.elapsed() < Duration::from_secs(5), "waited");
    assert!(layer.request_counts(answering(&answers)).is_err());

    drop(gate);
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    shell.turn();
    assert!(windows.lock().expect("windows").is_empty());
    assert!(answers.lock().expect("answers").is_empty());
    // The abandoned read let go of the layer, so dropping the shell's hold frees it.
    let weak = Arc::downgrade(&layer);
    drop(layer);
    let dropping = Instant::now();
    while weak.upgrade().is_some() {
        assert!(dropping.elapsed() < BOUND, "a read kept the layer");
        std::thread::yield_now();
    }
}

/// What a shell's test that can see only the host waits on (#472): nothing else a safe shell
/// holds says that the layer's scratch directory is gone.
#[test]
fn a_layer_a_read_was_the_last_to_hold_drops_its_host_after_its_scratch_directory() {
    let (told, going) = channel();
    let directory = Arc::<OnceLock<PathBuf>>::default();
    let (layer, shell, account) = started_with(Some(Arc::new(Going {
        directory: directory.clone(),
        told,
    })));
    let scratch = {
        let mut session = layer.session.lock().expect("session");
        // Already open, so this only says where.
        let open = session.app_mut().open_scratch("sift-ephemeral");
        open.expect("open").to_path_buf()
    };
    directory.set(scratch.clone()).expect("set once");
    let gate = Gate::on(&layer);
    observed(&layer, Some(account));
    shell.turn();
    gate.wait();

    layer.shut_down();
    let weak = Arc::downgrade(&layer);
    drop(layer);
    assert_eq!(weak.strong_count(), 1, "the read does not hold the layer");
    assert!(scratch.is_dir(), "removed under the read");
    assert_eq!(going.try_recv(), Err(TryRecvError::Empty));

    drop(gate);
    let (there, thread) = going.recv_timeout(BOUND).expect("the read kept the layer");
    assert_eq!(thread.as_deref(), Some("sift-reads"));
    assert!(!there, "the host went before the directory: {scratch:?}");
}

#[test]
fn refreshes_asked_for_together_are_one_and_one_asked_during_it_is_another() {
    let (layer, shell, _) = started();
    let gate = Gate::on(&layer);
    let answers = Answers::default();
    let ask = || layer.request_counts(answering(&answers)).expect("asked");
    let first = ask();
    gate.wait();
    gate.step(1);
    // The first is under way. These wait for the next, together.
    let (second, third) = (ask(), ask());
    assert_eq!((first, second, third), (1, 2, 3));
    drop(gate);
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    assert!(answers.lock().expect("answers").is_empty(), "off the loop");
    shell.settle(&layer);
    assert_eq!(
        *answers.lock().expect("answers"),
        [1, 2, 3].map(|ticket| (ticket, CountAnswer::Read))
    );
    layer.shut_down();
}

#[test]
fn a_list_that_changed_twice_before_the_loop_turned_is_delivered_once() {
    let (layer, shell, account) = started();
    let (_, windows) = observed(&layer, Some(account));
    shell.settle(&layer);
    let full = windows.lock().expect("windows").pop().expect("drawn");
    for n in 1..=2 {
        let row = {
            let mut session = layer.session.lock().expect("session");
            session.app_mut().account("mail").expect("open").ids.next()
        };
        let session = layer.session.lock().expect("session");
        let open = session.app().accounts().next().expect("mail").1;
        sift_app::insert_message(open, row, "new", 2_000_000_000_000 + n).expect("insert");
        drop(session);
        layer.ask_rows();
        assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    }
    shell.settle(&layer);
    assert_eq!(*windows.lock().expect("windows"), [(full + 2).min(50)]);
    layer.shut_down();
}
