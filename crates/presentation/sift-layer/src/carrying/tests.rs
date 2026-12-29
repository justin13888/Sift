//! D-156's lane: a long gesture lets the shell in between its steps, says how far it has got,
//! and stops where a quit finds it.

use std::sync::Arc;
use std::time::Instant;

use sift_foundation::identity::LocalId;
use sift_session::gesture::Gesture;

use super::*;
use crate::reads::tests::{BOUND, Gate, Loop, observed, started};

const ARCHIVE: &str = "message.archive";

/// A started layer with `messages` more than its account synchronized, and only those selected.
fn selected(messages: u64) -> (Arc<Layer>, Loop) {
    let (layer, shell, _) = started();
    let ids = {
        let mut session = layer.session.lock().expect("session");
        let account = session.app_mut().account("mail").expect("open");
        let ids: Vec<_> = (0..messages).map(|_| account.ids.next()).collect();
        for (id, at) in ids.iter().zip(1_000..) {
            sift_app::insert_message(account, *id, "a message", at).expect("insert");
        }
        ids
    };
    layer.select(ids, false).expect("selected");
    (layer, shell)
}

fn queued(layer: &Layer) -> usize {
    let mut session = layer.session.lock().expect("session");
    session.app_mut().account("mail").expect("open").queue.len()
}

fn heard(shell: &Loop) -> Vec<GestureProgress> {
    core::mem::take(&mut *shell.gestures.lock().expect("gestures"))
}

#[test]
fn a_gesture_at_the_limit_is_made_in_the_call_and_one_past_it_is_not() {
    let limit = u64::from(step_messages());
    let (layer, shell) = selected(limit);
    let done = layer.invoke(ARCHIVE, None, false).expect("made");
    assert!(!done.running);
    assert_eq!(
        (done.enqueued, done.total),
        (step_messages(), step_messages())
    );
    assert!(!layer.undo_last().expect("undone").running);
    shell.settle(&layer);
    assert_eq!(heard(&shell), []);
    layer.shut_down();

    let (layer, shell) = selected(limit + 1);
    let done = layer.invoke(ARCHIVE, None, false).expect("begun");
    assert!(done.running && done.mutated);
    assert_eq!((done.enqueued, done.total), (0, step_messages() + 1));
    shell.settle(&layer);
    let ended = heard(&shell).pop().expect("told");
    assert_eq!(ended.stage, GestureStage::Finished);
    assert_eq!((ended.enqueued, ended.skipped), (step_messages() + 1, 0));
    assert_eq!(ended.done, ended.total);
    assert_eq!(layer.undoable().expect("one").messages, ended.total);

    // And so is taking it back.
    assert!(layer.undo_last().expect("begun").running);
    shell.settle(&layer);
    let ended = heard(&shell).pop().expect("told");
    assert_eq!(ended.stage, GestureStage::Finished);
    assert!(ended.undoing);
    assert!(layer.undoable().is_err());
    layer.shut_down();
}

#[test]
fn the_shell_is_let_in_between_two_steps_and_can_start_no_other_gesture() {
    let messages = 3 * u64::from(step_messages());
    let (layer, shell) = selected(messages);
    let gate = Gate::on(&layer);
    layer.invoke(ARCHIVE, None, false).expect("begun");
    gate.wait();
    while layer.gesture_progress().expect("running").done == 0 {
        assert_eq!(queued(&layer), 0, "written before it was checked");
        gate.step(1);
    }
    assert_eq!(queued(&layer), step_messages() as usize);
    assert!(!layer.action_available("message.flag").expect("known"));
    assert!(layer.invoke("message.flag", None, false).is_err());
    assert!(layer.undo_last().is_err());
    assert!(layer.undoable().is_err());

    // However many steps the loop was away for, it is told once, and of the last.
    heard(&shell);
    shell.turn();
    let told = heard(&shell);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].stage, GestureStage::Running);
    assert_eq!(told[0].done, step_messages());

    drop(gate);
    shell.settle(&layer);
    assert_eq!(queued(&layer) as u64, messages);
    assert_eq!(
        heard(&shell).last().expect("told").stage,
        GestureStage::Finished
    );
    assert!(layer.action_available("message.flag").expect("known"));
    layer.shut_down();
}

#[test]
fn a_list_asked_for_during_a_gesture_is_read_before_it_ends() {
    let (layer, shell) = selected(4 * u64::from(step_messages()));
    let gate = Gate::on(&layer);
    layer.invoke(ARCHIVE, None, false).expect("begun");
    gate.wait();
    let (_, windows) = observed(&layer, None);
    shell.turn();
    let asked = Instant::now();
    while windows.lock().expect("windows").is_empty() {
        assert!(asked.elapsed() < BOUND, "the list was never read");
        assert!(
            layer.gesture_progress().is_ok(),
            "the gesture was done before the list was read"
        );
        gate.step(1);
        shell.turn();
    }
    drop(gate);
    shell.settle(&layer);
    layer.shut_down();
}

#[test]
fn a_gesture_that_cannot_be_made_over_all_of_it_ends_refused() {
    let (layer, shell) = selected(u64::from(step_messages()) + 1);
    // Nothing of it is flagged, which only reading it can say.
    layer.invoke("message.unflag", None, false).expect("begun");
    shell.settle(&layer);
    let ended = heard(&shell).pop().expect("told");
    assert_eq!(ended.stage, GestureStage::Refused);
    assert_eq!((ended.enqueued, ended.done), (0, 0));
    assert_eq!(queued(&layer), 0);
    assert!(layer.gesture_progress().is_err());
    layer.shut_down();
}

#[test]
fn a_gesture_over_what_is_already_so_ends_finished_with_nothing_left_out() {
    // #476: nothing recorded is a refusal only where something was to be.
    let (layer, shell) = selected(u64::from(step_messages()) + 1);
    let total = step_messages() + 1;
    let mut ends = Vec::new();
    for _ in 0..2 {
        layer.invoke("message.flag", None, false).expect("begun");
        shell.settle(&layer);
        let ended = heard(&shell).pop().expect("told");
        assert_eq!((ended.done, ended.total), (total, total));
        ends.push((ended.stage, ended.enqueued, ended.skipped));
    }
    assert_eq!(
        ends,
        [
            (GestureStage::Finished, total, 0),
            (GestureStage::Finished, 0, 0)
        ]
    );
    assert_eq!(layer.undoable().expect("the first's").messages, total);
    layer.shut_down();
}

#[test]
fn a_gesture_made_in_the_call_counts_what_was_already_so_in_its_total() {
    let (layer, shell) = selected(3);
    for enqueued in [3, 0] {
        let done = layer.invoke("message.flag", None, false).expect("made");
        assert_eq!((done.enqueued, done.skipped, done.total), (enqueued, 0, 3));
        assert!(done.mutated && !done.running);
    }
    shell.settle(&layer);
    layer.shut_down();
}

#[test]
fn a_gesture_that_did_nothing_and_left_something_out_says_how_much() {
    let ended = |unchanged: usize, skipped: usize| {
        let of = |n: usize| (0..n).map(|n| LocalId::from_u128(n as u128));
        GestureProgress::ended(&Ended {
            progress: Progress {
                intent: "flag",
                undoing: false,
                done: 5,
                total: 5,
            },
            outcome: Ok(Gesture {
                action: "message.flag",
                mutates: true,
                intent: Some("flag"),
                undo_group: 1,
                enqueued: Vec::new(),
                unchanged: of(unchanged).collect(),
                skipped: of(skipped).map(|m| (m, String::new())).collect(),
                optimistic: true,
            }),
        })
    };
    let refused = ended(3, 2);
    assert_eq!(
        (refused.stage, refused.skipped, refused.total),
        (GestureStage::Refused, 2, 5)
    );
    assert_eq!(ended(5, 0).stage, GestureStage::Finished);
}

#[test]
fn a_quit_stops_a_gesture_between_two_steps_and_hears_nothing() {
    // D-70: the quit waits for no step, and what was recorded stays to be sent (D-86).
    let (layer, shell) = selected(3 * u64::from(step_messages()));
    let gate = Gate::on(&layer);
    layer.invoke(ARCHIVE, None, false).expect("begun");
    gate.wait();
    while layer.gesture_progress().expect("running").done == 0 {
        gate.step(1);
    }
    let quitting = Instant::now();
    layer.shut_down();
    assert!(quitting.elapsed() < BOUND, "waited");
    drop(gate);
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    shell.turn();
    assert_eq!(heard(&shell), []);
    assert_eq!(queued(&layer), step_messages() as usize);
}
