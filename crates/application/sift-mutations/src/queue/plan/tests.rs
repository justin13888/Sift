//! What a batch does to the queue, and what deciding it costs.

use super::*;

fn msg(n: usize) -> LocalId {
    LocalId::from_u128(n as u128)
}

/// `intent` over the messages of `over`, identified from `first`.
fn batch(
    first: usize,
    over: core::ops::Range<usize>,
    intent: &Intent,
) -> Vec<(u128, LocalId, Intent)> {
    over.enumerate()
        .map(|(n, message)| ((first + n) as u128, msg(message), intent.clone()))
        .collect()
}

fn outcomes(plan: &Plan<'_>) -> Vec<Enqueued> {
    plan.planned().iter().map(|p| p.outcome).collect()
}

/// Every message is as it was before the change that is queued.
fn unmoved(_: LocalId, _: &Intent, _: &[&Intent]) -> bool {
    true
}

/// Every entry as the queue holds it, but for when it was made.
fn held(queue: &Queue) -> Vec<(u128, LocalId, Intent, u64)> {
    let entries = queue.entries().iter();
    entries
        .map(|q| (q.id, q.message, q.intent.clone(), q.sequence))
        .collect()
}

#[test]
fn a_plan_that_is_dropped_changed_nothing() {
    let mut queue = Queue::new();
    queue
        .plan(batch(1, 0..3, &Intent::MarkRead), unmoved)
        .apply(0);
    let (before, revision) = (held(&queue), queue.revision());
    let _ = queue.plan(batch(10, 0..5, &Intent::MarkUnread), unmoved);
    assert_eq!(held(&queue), before);
    assert_eq!(queue.revision(), revision);
}

#[test]
fn a_batch_does_what_its_intents_one_at_a_time_would() {
    // Every outcome in one batch: message 0 is replaced, 1 cancelled, 2 and 3 kept — 2 behind
    // an entry a request has carried, 3 new.
    let start = || {
        let mut queue = Queue::new();
        queue.enqueue(1, msg(0), Intent::MoveTo { folder: 1 }, 0);
        queue.enqueue(2, msg(1), Intent::Archive, 0);
        queue.enqueue(3, msg(1), Intent::Flag, 0);
        queue.enqueue(4, msg(2), Intent::Flag, 0);
        queue.mark_issued(4);
        queue.set_state(4, State::Pending);
        queue
    };
    let given = [
        (10, msg(0), Intent::MoveTo { folder: 2 }),
        (11, msg(1), Intent::Unflag),
        (12, msg(2), Intent::Unflag),
        (13, msg(3), Intent::Archive),
    ];
    let mut singly = start();
    let one_by_one: Vec<Enqueued> = given
        .iter()
        .cloned()
        .map(|(id, message, intent)| singly.enqueue(id, message, intent, 5))
        .collect();
    let mut together = start();
    let plan = together.plan(given, unmoved);
    assert_eq!(outcomes(&plan), one_by_one);
    assert_eq!(
        one_by_one,
        [
            Enqueued::Replaced { survivor: 1 },
            Enqueued::Annihilated { earlier: 3 },
            Enqueued::Kept {
                id: 12,
                sequence: 1
            },
            Enqueued::Kept {
                id: 13,
                sequence: 0
            },
        ]
    );
    plan.apply(5);
    assert_eq!(held(&together), held(&singly));

    // What was cancelled uncovered an earlier intent of the same message, which is what the
    // next one now meets.
    let next = together.plan([(20, msg(1), Intent::MoveTo { folder: 3 })], unmoved);
    assert_eq!(outcomes(&next), [Enqueued::Replaced { survivor: 2 }]);
}

#[test]
fn a_message_named_twice_in_a_batch_is_planned_once() {
    let mut queue = Queue::new();
    let plan = queue.plan(
        [
            (1, msg(1), Intent::MarkRead),
            (2, msg(1), Intent::MarkUnread),
        ],
        unmoved,
    );
    assert_eq!(
        outcomes(&plan),
        [Enqueued::Kept { id: 1, sequence: 0 }],
        "the second would have been decided against a queue the first had not changed yet"
    );
}

#[test]
fn a_plan_sees_what_anything_else_did_to_the_queue_since_the_last() {
    let mut queue = Queue::new();
    queue.plan(batch(1, 0..3, &Intent::Flag), unmoved).apply(0);
    // The first entry goes, so every other one moves, and the last stops being pending.
    queue.confirm(1);
    queue.set_state(3, State::Expired);
    let plan = queue.plan(batch(10, 0..3, &Intent::Unflag), unmoved);
    assert_eq!(
        outcomes(&plan),
        [
            Enqueued::Kept {
                id: 10,
                sequence: 1
            },
            Enqueued::Annihilated { earlier: 2 },
            Enqueued::Kept {
                id: 12,
                sequence: 1
            },
        ]
    );
}

#[test]
fn a_pair_cancels_only_where_the_message_is_said_to_be_as_the_later_one_asks() {
    // #483. The later one takes the place of the earlier, so one request goes and not two.
    let mut queue = Queue::new();
    queue
        .plan(batch(1, 0..2, &Intent::MarkRead), unmoved)
        .apply(0);
    let plan = queue.plan(batch(10, 0..2, &Intent::MarkUnread), |message, _, _| {
        message == msg(0)
    });
    assert_eq!(
        outcomes(&plan),
        [
            Enqueued::Annihilated { earlier: 1 },
            Enqueued::Replaced { survivor: 2 },
        ]
    );
    plan.apply(0);
    assert_eq!(held(&queue), [(2, msg(1), Intent::MarkUnread, 0)]);
}

#[test]
fn what_is_asked_of_a_pair_names_the_other_changes_that_may_reach_the_server() {
    let mut queue = Queue::new();
    let mut add = |id, message, intent: Intent, state: Option<State>| {
        queue.enqueue(id, msg(message), intent, 0);
        match state {
            Some(State::Settled) => assert!(queue.confirm(id)),
            Some(state) => assert!(queue.mark_issued(id) && queue.set_state(id, state)),
            None => {}
        }
    };
    add(1, 0, Intent::Unflag, Some(State::Settled));
    add(2, 0, Intent::MarkRead, Some(State::Expired));
    add(3, 0, Intent::DeleteToTrash, Some(State::Issued));
    add(4, 1, Intent::ReportJunk, None);
    add(5, 0, Intent::Archive, None);
    add(6, 0, Intent::Flag, None);
    // Stopped before any request carried it, so nothing will come of it.
    add(7, 2, Intent::MarkRead, None);
    assert!(queue.set_state(7, State::Expired));
    queue.enqueue(8, msg(2), Intent::Flag, 0);

    let asked = std::cell::RefCell::new(Vec::new());
    let _ = queue.plan(batch(10, 0..3, &Intent::Unflag), |message, _, others| {
        let others: Vec<Intent> = others.iter().map(|other| (*other).clone()).collect();
        asked.borrow_mut().push((message, others));
        true
    });
    assert_eq!(
        asked.into_inner(),
        [
            (
                msg(0),
                vec![
                    Intent::MarkRead,
                    Intent::DeleteToTrash,
                    Intent::Archive,
                    Intent::Unflag,
                ]
            ),
            (msg(2), vec![]),
        ],
        "message 1 has no pair that would cancel"
    );
}

#[test]
fn no_pair_cancels_between_a_restart_and_the_sync_after_it() {
    // #483. What was applied before the restart and not yet synced is in no record, so nothing
    // can say that the server is where the first of the two found it.
    let mut queue = Queue::new();
    queue.restore([]);
    queue.enqueue(1, msg(0), Intent::Flag, 0);
    assert_eq!(
        queue.enqueue(2, msg(0), Intent::Unflag, 0),
        Enqueued::Replaced { survivor: 1 }
    );
    queue.retire_confirmed();
    assert_eq!(
        queue.enqueue(3, msg(0), Intent::Flag, 0),
        Enqueued::Annihilated { earlier: 1 }
    );
}

/// How many entries are gone through for a gesture over `messages` messages and its undo, taken
/// `step` at a time over a queue that already holds `queued`.
fn examined(messages: usize, step: usize, queued: usize) -> usize {
    let mut queue = Queue::new();
    queue
        .plan(
            batch(1, messages..messages + queued, &Intent::Flag),
            unmoved,
        )
        .apply(0);
    let before = queue.latest.examined;
    for (gesture, intent) in [Intent::Archive, Intent::MoveTo { folder: 1 }]
        .iter()
        .enumerate()
    {
        for from in (0..messages).step_by(step) {
            let to = messages.min(from + step);
            let first = (gesture + 1) * 1_000_000 + from;
            queue.plan(batch(first, from..to, intent), unmoved).apply(0);
        }
    }
    assert_eq!(queue.len(), messages + queued);
    queue.latest.examined - before
}

#[test]
fn what_deciding_a_message_costs_does_not_grow_with_the_gesture() {
    // #469. Each message used to be looked for among everything queued, so a gesture ten times
    // as long cost a hundred times as much. Now nothing is gone through for it at all, taken
    // whole or in steps, and whatever was queued before.
    for messages in [1_000, 10_000] {
        for step in [200, messages] {
            assert_eq!(examined(messages, step, 500), 0, "{messages} by {step}");
        }
    }

    // Once something else has changed the queue it is gone through once, for the whole batch.
    let mut queue = Queue::new();
    queue
        .plan(batch(1, 0..1_000, &Intent::Archive), unmoved)
        .apply(0);
    queue.mark_issued(1);
    let before = queue.latest.examined;
    queue
        .plan(
            batch(5_000, 0..1_000, &Intent::MoveTo { folder: 1 }),
            unmoved,
        )
        .apply(0);
    assert_eq!(queue.latest.examined - before, 1_000);
}

#[test]
fn a_queue_that_has_been_emptied_keeps_no_index() {
    let mut queue = Queue::new();
    queue
        .plan(batch(0, 0..50, &Intent::MarkRead), unmoved)
        .apply(0);
    for id in 0..50 {
        queue.confirm(id);
    }
    assert_eq!(queue.latest.places.capacity(), 0);

    queue
        .plan(batch(100, 0..50, &Intent::MarkRead), unmoved)
        .apply(0);
    queue
        .plan(batch(200, 0..50, &Intent::MarkUnread), unmoved)
        .apply(0);
    assert!(queue.is_empty());
    assert_eq!(queue.latest.places.capacity(), 0);
}
