//! D-158's slot: the call reads nothing, the latest request is the only one answered, and what is
//! selected is never part of what was asked for.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sift_foundation::shell_loop;

use super::*;
use crate::carrying::step_messages;
use crate::reads::tests::{BOUND, Gate, observed, started};

const ALL: &str = "before:2999-01-01";
const ARCHIVE: &str = "message.archive";

type Pages = Arc<Mutex<Vec<(u64, Result<Vec<LocalId>, Unanswered>)>>>;

fn paging(pages: &Pages) -> impl FnOnce(u64, LocalAnswer) + Send + 'static {
    let pages = pages.clone();
    move |ticket, answer| {
        assert!(shell_loop::is_current(), "answered off the shell's loop");
        let ids = answer.map(|report| report.hits.iter().map(|h| h.row.id).collect());
        pages.lock().expect("pages").push((ticket, ids));
    }
}

fn selecting(pages: &Pages) -> impl FnOnce(u64, EveryAnswer) + Send + 'static {
    let pages = pages.clone();
    move |ticket, answer| {
        assert!(shell_loop::is_current(), "answered off the shell's loop");
        pages.lock().expect("pages").push((ticket, answer));
    }
}

fn heard(pages: &Pages) -> Vec<(u64, Result<Vec<LocalId>, Unanswered>)> {
    core::mem::take(&mut *pages.lock().expect("pages"))
}

fn selection(layer: &Layer) -> (Vec<LocalId>, bool) {
    let session = layer.session.lock().expect("session");
    let app = session.app();
    (app.selection.clone(), app.selection_from_search)
}

/// Store `messages` more, as if a sync had, and answer them.
fn arriving(layer: &Layer, messages: usize) -> Vec<LocalId> {
    let mut session = layer.session.lock().expect("session");
    let account = session.app_mut().account("mail").expect("open");
    let ids: Vec<LocalId> = (0..messages).map(|_| account.ids.next()).collect();
    for (id, at) in ids.iter().zip(1_000..) {
        sift_app::insert_message(account, *id, "a message", at).expect("insert");
    }
    ids
}

#[test]
fn a_search_is_made_on_the_lane_and_answered_on_the_loop() {
    let (layer, shell, account) = started();
    let gate = Gate::on(&layer);
    let pages = Pages::default();
    let asked = Instant::now();
    let ticket = layer
        .search(ALL, Some(account), None, 2, paging(&pages))
        .expect("asked");
    assert!(asked.elapsed() < Duration::from_secs(5), "waited");
    gate.wait();
    shell.turn();
    assert!(heard(&pages).is_empty(), "answered before it was made");
    drop(gate);
    shell.settle(&layer);
    let first = heard(&pages);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, ticket);
    assert_eq!(first[0].1.as_ref().expect("found").len(), 2);

    // The next page starts after it.
    let next: Arc<Mutex<Option<Cursor>>> = Arc::default();
    let told = next.clone();
    layer
        .search(ALL, None, None, 2, move |_, answer| {
            *told.lock().expect("next") = answer.expect("found").next;
        })
        .expect("asked");
    shell.settle(&layer);
    let next = next.lock().expect("next").expect("more");
    layer
        .search_more(ALL, None, None, next, 2, paging(&pages))
        .expect("asked");
    shell.settle(&layer);
    let second = heard(&pages).remove(0).1.expect("found");
    assert!(!second.is_empty());
    assert!(
        second
            .iter()
            .all(|id| !first[0].1.as_ref().expect("found").contains(id))
    );
    layer.shut_down();
}

#[test]
fn a_newer_keystroke_takes_the_place_of_an_older_one_wherever_that_had_got_to() {
    let (layer, shell, _) = started();
    let pages = Pages::default();
    let mut met = 0;
    for steps in 0.. {
        let gate = Gate::on(&layer);
        layer
            .search(ALL, None, None, 50, paging(&pages))
            .expect("asked");
        gate.wait();
        for _ in 0..steps {
            gate.onward();
            if !gate.arrives(Duration::from_millis(500)) {
                break;
            }
        }
        let made = layer.local_search.lock().expect("slot").made.is_some();
        let newer = layer
            .search("is:unread", None, None, 50, paging(&pages))
            .expect("asked");
        drop(gate);
        shell.settle(&layer);
        let answers = heard(&pages);
        assert_eq!(answers.len(), 1, "after {steps} steps: {answers:?}");
        assert_eq!(answers[0].0, newer, "after {steps} steps");
        met = steps;
        if made {
            // The older one was finished and waiting for the loop: as late as it can be.
            break;
        }
    }
    assert!(met > 2, "a search of {met} steps is not let go of");
    layer.shut_down();
}

#[test]
fn a_list_asked_for_during_a_search_is_read_before_it_ends() {
    let (layer, shell, _) = started();
    let gate = Gate::on(&layer);
    let pages = Pages::default();
    layer
        .search(ALL, None, None, 50, paging(&pages))
        .expect("asked");
    gate.wait();
    let (_, windows) = observed(&layer, None);
    shell.turn();
    let asked = Instant::now();
    while windows.lock().expect("windows").is_empty() {
        assert!(asked.elapsed() < BOUND, "the list was never read");
        assert!(heard(&pages).is_empty(), "searched before the list");
        gate.step(1);
        shell.turn();
    }
    drop(gate);
    shell.settle(&layer);
    assert_eq!(heard(&pages).len(), 1);
    layer.shut_down();
}

#[test]
fn a_cancelled_search_is_never_answered() {
    let (layer, shell, _) = started();
    let pages = Pages::default();
    let gate = Gate::on(&layer);
    layer
        .search(ALL, None, None, 50, paging(&pages))
        .expect("asked");
    gate.wait();
    layer.cancel_search().expect("cancelled");
    drop(gate);
    shell.settle(&layer);

    // Nor one already made, whose hop the loop has not turned to.
    layer
        .search(ALL, None, None, 50, paging(&pages))
        .expect("asked");
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    layer.cancel_search().expect("cancelled");
    shell.settle(&layer);
    assert!(heard(&pages).is_empty());
    layer.shut_down();
}

#[test]
fn a_search_of_an_account_that_goes_is_answered_failed_and_a_quit_answers_nothing() {
    let (layer, shell, account) = started();
    let pages = Pages::default();
    let gate = Gate::on(&layer);
    layer
        .search(ALL, Some(account), None, 50, paging(&pages))
        .expect("asked");
    gate.wait();
    gate.step(1);
    layer
        .request_forget_account(account, |_, _| {})
        .expect("asked");
    assert!(layer.account_worker.get().expect("lane").wait_idle(BOUND));
    drop(gate);
    shell.settle(&layer);
    assert_eq!(heard(&pages), [(1, Err(Unanswered::Failed))]);

    let gate = Gate::on(&layer);
    layer
        .search(ALL, None, None, 50, paging(&pages))
        .expect("asked");
    gate.wait();
    let quitting = Instant::now();
    layer.shut_down();
    assert!(quitting.elapsed() < Duration::from_secs(5), "waited");
    drop(gate);
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    shell.turn();
    assert!(heard(&pages).is_empty());
    assert!(layer.search(ALL, None, None, 50, paging(&pages)).is_err());
}

#[test]
fn a_search_that_panics_is_answered_as_one() {
    let (layer, shell, _) = started();
    let pages = Pages::default();
    *layer.between_reads.lock().expect("between") =
        Some(Arc::new(|| panic!("a step of a search panicked")));
    layer
        .search(ALL, None, None, 50, paging(&pages))
        .expect("asked");
    shell.settle(&layer);
    *layer.between_reads.lock().expect("between") = None;
    assert_eq!(heard(&pages), [(1, Err(Unanswered::Panicked))]);
    layer.shut_down();
}

/// Ask for every hit of [`ALL`], and stop before its first step.
fn half_gathered(layer: &Layer, pages: &Pages) -> Gate {
    let gate = Gate::on(layer);
    layer
        .select_every_hit(ALL, None, None, Shown::default(), selecting(pages))
        .expect("asked");
    gate.wait();
    gate.step(1);
    gate
}

#[test]
fn no_gesture_is_made_over_a_half_gathered_selection() {
    let (layer, shell, _) = started();
    let ids = arriving(&layer, 3);
    layer.select(ids[..1].to_vec(), false).expect("selected");
    let pages = Pages::default();
    let gate = half_gathered(&layer, &pages);
    assert_eq!(selection(&layer), (Vec::new(), false));
    assert!(!layer.action_available(ARCHIVE).expect("known"));
    assert!(layer.invoke(ARCHIVE, None, false).is_err());

    // What arrives while it is gathered was not there to be asked for.
    let late = arriving(&layer, 2);
    drop(gate);
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    assert!(selection(&layer).0.is_empty(), "selected off the loop");
    shell.settle(&layer);
    let answers = heard(&pages);
    let every = answers[0].1.clone().expect("selected");
    assert_eq!(selection(&layer), (every.clone(), true));
    assert!(ids.iter().all(|id| every.contains(id)));
    assert!(late.iter().all(|id| !every.contains(id)));

    // Asked again, as a shell does once the servers have added to its list: what the list gained,
    // and still nothing that arrived.
    let gained = Shown {
        server: vec![late[0]],
        ..Shown::default()
    };
    layer
        .select_every_hit(ALL, None, None, gained, selecting(&pages))
        .expect("asked");
    shell.settle(&layer);
    let mut again = heard(&pages)[0].1.clone().expect("selected");
    assert_eq!(again.pop(), Some(late[0]));
    assert_eq!(again, every);

    // But a selection of its own starts over, and covers all that has arrived.
    layer.select(Vec::new(), true).expect("selected");
    layer
        .select_every_hit(ALL, None, None, Shown::default(), selecting(&pages))
        .expect("asked");
    shell.settle(&layer);
    let afresh = heard(&pages)[0].1.clone().expect("selected");
    assert!(late.iter().all(|id| afresh.contains(id)));
    layer.shut_down();
}

#[test]
fn a_selection_arriving_during_a_long_gesture_changes_nothing_in_it() {
    let (layer, shell, _) = started();
    let many = step_messages() as usize * 2 + 1;
    let ids = arriving(&layer, many);
    layer.select(ids, false).expect("selected");
    let gate = Gate::on(&layer);
    assert!(layer.invoke(ARCHIVE, None, false).expect("begun").running);
    gate.wait();
    let pages = Pages::default();
    layer
        .select_every_hit(ALL, None, None, Shown::default(), selecting(&pages))
        .expect("asked");
    while heard_none(&pages) {
        gate.onward();
        if !gate.arrives(Duration::from_millis(500)) {
            break;
        }
        shell.turn();
    }
    drop(gate);
    shell.settle(&layer);
    let ended = *shell
        .gestures
        .lock()
        .expect("gestures")
        .last()
        .expect("told");
    assert_eq!(ended.stage, crate::GestureStage::Finished);
    assert_eq!(ended.enqueued as usize, many);
    layer.shut_down();
}

fn heard_none(pages: &Pages) -> bool {
    pages.lock().expect("pages").is_empty()
}

#[test]
fn a_selection_whose_place_was_taken_is_never_made() {
    let (layer, shell, _) = started();
    let ids = arriving(&layer, 2);
    let pages = Pages::default();
    // Another selection, which keeps the search that is on screen.
    let gate = half_gathered(&layer, &pages);
    layer.select(ids.clone(), true).expect("selected");
    drop(gate);
    shell.settle(&layer);
    assert_eq!(selection(&layer), (ids, true));

    // A search.
    let gate = half_gathered(&layer, &pages);
    let found = Pages::default();
    layer
        .search(ALL, None, None, 5, paging(&found))
        .expect("asked");
    drop(gate);
    shell.settle(&layer);
    assert!(selection(&layer).0.is_empty());
    assert_eq!(heard(&found).len(), 1);
    assert!(heard(&pages).is_empty());
    layer.shut_down();
}

#[test]
fn with_no_window_nothing_is_selected_and_no_gesture_is_made() {
    let (layer, shell, _) = started();
    let ids = arriving(&layer, 2);
    layer.set_window_present(true).expect("opened");
    layer.select(ids.clone(), true).expect("selected");
    assert!(layer.action_available(ARCHIVE).expect("known"));
    layer.set_window_present(false).expect("closed");
    assert_eq!(selection(&layer), (Vec::new(), false));
    assert!(!layer.action_available(ARCHIVE).expect("known"));
    assert!(layer.invoke(ARCHIVE, None, false).is_err());

    // Nor does one that was still being gathered arrive once it is gone, whether it was half
    // gathered or only its hop was left.
    for gathered in [false, true] {
        layer.set_window_present(true).expect("opened");
        let pages = Pages::default();
        let gate = half_gathered(&layer, &pages);
        let gate = (!gathered).then_some(gate);
        if gathered {
            assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
        }
        layer.set_window_present(false).expect("closed");
        drop(gate);
        shell.settle(&layer);
        assert!(heard(&pages).is_empty(), "gathered: {gathered}");
        assert_eq!(selection(&layer), (Vec::new(), false));
    }

    // Opening a window leaves what is selected in it alone.
    layer.select(ids.clone(), false).expect("selected");
    layer.set_window_present(true).expect("opened");
    assert_eq!(selection(&layer), (ids, false));
    layer.shut_down();
}

#[test]
fn an_account_removed_before_the_selection_is_made_fails_it_and_leaves_it_empty() {
    let (layer, shell, account) = started();
    let pages = Pages::default();
    layer
        .select_every_hit(ALL, None, None, Shown::default(), selecting(&pages))
        .expect("asked");
    // Gathered, and its hop not turned to: it holds messages of the account that goes.
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    layer
        .request_forget_account(account, |_, _| {})
        .expect("asked");
    assert!(layer.account_worker.get().expect("lane").wait_idle(BOUND));
    shell.settle(&layer);
    assert_eq!(heard(&pages), [(1, Err(Unanswered::Failed))]);
    assert!(selection(&layer).0.is_empty());

    // One that is not held is refused in the call, and leaves the selection alone.
    let kept = vec![LocalId::from_u128(7)];
    layer.select(kept.clone(), true).expect("selected");
    assert!(
        layer
            .select_every_hit(
                ALL,
                Some(account),
                None,
                Shown::default(),
                selecting(&pages)
            )
            .is_err()
    );
    assert_eq!(selection(&layer), (kept, true));
    layer.shut_down();
}

#[test]
fn whichever_kind_of_request_was_replaced_is_never_answered() {
    let (layer, shell, _) = started();
    let (told, next) = (Arc::new(Mutex::new(None)), Pages::default());
    let place = told.clone();
    layer
        .search(ALL, None, None, 2, move |_, answer| {
            *place.lock().expect("place") = answer.expect("found").next;
        })
        .expect("asked");
    shell.settle(&layer);
    let place = told.lock().expect("place").expect("more");

    type Ask<'a> = &'a dyn Fn(&Pages) -> u64;
    let search: Ask<'_> = &|pages| {
        layer
            .search(ALL, None, None, 50, paging(pages))
            .expect("asked")
    };
    let more: Ask<'_> = &|pages| {
        layer
            .search_more(ALL, None, None, place, 50, paging(pages))
            .expect("asked")
    };
    let every: Ask<'_> = &|pages| {
        layer
            .select_every_hit(ALL, None, None, Shown::default(), selecting(pages))
            .expect("asked")
    };
    let kinds = [("search", search), ("more", more), ("every", every)];
    for (older, ask_older) in kinds {
        for (newer, ask_newer) in kinds {
            // Not begun, begun, and with its answer waiting for the loop.
            for got_to in 0..3 {
                let what = format!("{newer} over {older}, {got_to}");
                let replaced = Pages::default();
                let gate = Gate::on(&layer);
                ask_older(&replaced);
                gate.wait();
                if got_to == 1 {
                    gate.step(1);
                }
                let gate = if got_to < 2 {
                    gate
                } else {
                    drop(gate);
                    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
                    assert!(layer.local_search.lock().expect("slot").made.is_some());
                    Gate::on(&layer)
                };
                let ticket = ask_newer(&next);
                if got_to == 2 {
                    gate.wait();
                }
                // The loop turns with the newer one not made: an older answer must not reach it
                // under the newer one's name either.
                shell.turn();
                assert!(heard(&replaced).is_empty(), "{what}");
                assert!(heard(&next).is_empty(), "{what}");
                drop(gate);
                shell.settle(&layer);
                assert!(heard(&replaced).is_empty(), "{what}");
                let answers = heard(&next);
                assert_eq!(answers.len(), 1, "{what}");
                assert_eq!(answers[0].0, ticket, "{what}");
                // A replaced selection is not made either.
                let selected = if newer == "every" {
                    answers[0].1.clone().expect("selected")
                } else {
                    Vec::new()
                };
                if older == "every" || newer == "every" {
                    assert_eq!(selection(&layer).0, selected, "{what}");
                }
                layer.select(Vec::new(), true).expect("selected");
            }
        }
    }
    layer.shut_down();
}

#[test]
fn a_new_search_starts_every_hit_from_what_has_arrived_by_then() {
    let (layer, shell, _) = started();
    let pages = Pages::default();
    let every = |pages: &Pages| {
        layer
            .select_every_hit(ALL, None, None, Shown::default(), selecting(pages))
            .expect("asked");
        shell.settle(&layer);
        heard(pages).remove(0).1.expect("selected")
    };
    let before = every(&pages);
    let late = arriving(&layer, 1)[0];
    assert_eq!(every(&pages), before, "asked again for the same results");
    // The same query, and its results are drawn afresh.
    layer
        .search(ALL, None, None, 50, paging(&pages))
        .expect("asked");
    shell.settle(&layer);
    heard(&pages);
    assert!(every(&pages).contains(&late));
    layer.shut_down();
}

#[test]
fn a_selection_made_during_a_search_leaves_the_search_alone() {
    let (layer, shell, _) = started();
    let ids = arriving(&layer, 1);
    let pages = Pages::default();
    let gate = Gate::on(&layer);
    let ticket = layer
        .search(ALL, None, None, 50, paging(&pages))
        .expect("asked");
    gate.wait();
    gate.step(1);
    layer.select(ids.clone(), true).expect("selected");
    drop(gate);
    shell.settle(&layer);
    let answers = heard(&pages);
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, ticket);
    assert_eq!(selection(&layer).0, ids);
    layer.shut_down();
}

#[test]
fn a_selection_that_changed_under_every_hit_is_not_replaced_by_it() {
    let (layer, shell, _) = started();
    let kept = arriving(&layer, 1);
    let pages = Pages::default();
    // Made, and its hop not turned to: the epoch is all that says the selection is another.
    layer
        .select_every_hit(ALL, None, None, Shown::default(), selecting(&pages))
        .expect("asked");
    assert!(layer.reads_worker.get().expect("lane").wait_idle(BOUND));
    layer
        .session
        .lock()
        .expect("session")
        .app_mut()
        .selection
        .clone_from(&kept);
    layer.selection_changed();
    shell.settle(&layer);
    assert_eq!(heard(&pages), [(1, Err(Unanswered::Failed))]);
    assert_eq!(selection(&layer).0, kept);
    layer.shut_down();
}
