//! D-156's lane: a long gesture lets the shell in between its steps, says how far it has got,
//! and stops where a quit finds it.

use std::sync::Arc;
use std::time::Instant;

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
