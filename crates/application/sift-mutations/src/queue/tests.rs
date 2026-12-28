use super::*;
use sift_foundation::limits::L17_INTENT_EXPIRY;

fn msg(n: u128) -> LocalId {
    LocalId::from_u128(n)
}

#[test]
fn a_pair_that_returns_the_server_to_where_it_started_collapses() {
    assert_eq!(
        coalesce(&Intent::MarkRead, &Intent::MarkUnread),
        Coalesced::Annihilate
    );
    assert_eq!(
        coalesce(&Intent::Flag, &Intent::Unflag),
        Coalesced::Annihilate
    );
    assert_eq!(
        coalesce(
            &Intent::AddTag {
                name: "work".into()
            },
            &Intent::RemoveTag {
                name: "work".into()
            }
        ),
        Coalesced::Annihilate
    );
}

#[test]
fn tags_with_different_names_do_not_cancel() {
    assert_eq!(
        coalesce(
            &Intent::AddTag {
                name: "work".into()
            },
            &Intent::RemoveTag {
                name: "home".into()
            }
        ),
        Coalesced::Keep
    );
}

#[test]
fn a_report_never_collapses_with_its_opposite() {
    // The pair the rule exists to exclude. Reporting junk trains a classifier and
    // reporting not-junk trains it back: that is two things that happened at the server,
    // not "nothing happened". There is no final state to reason about.
    assert_eq!(
        coalesce(&Intent::ReportJunk, &Intent::ReportNotJunk),
        Coalesced::Keep
    );
    assert_eq!(
        coalesce(&Intent::ReportNotJunk, &Intent::ReportJunk),
        Coalesced::Keep
    );
}

#[test]
fn permanent_delete_coalesces_with_nothing() {
    for other in [Intent::Archive, Intent::MarkRead, Intent::Flag] {
        assert_eq!(
            coalesce(&other, &Intent::PermanentlyDelete),
            Coalesced::Keep
        );
        assert_eq!(
            coalesce(&Intent::PermanentlyDelete, &other),
            Coalesced::Keep
        );
    }
}

#[test]
fn an_undo_inside_one_flush_interval_costs_nothing() {
    // D-86's saving, arriving for free: "archive and its compensation within one flush
    // interval have no net server effect and collapse to nothing, with no mechanism
    // that knows what an undo window is". That is *why* the undo window withholds
    // nothing.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::MarkRead, 0);
    assert_eq!(
        q.enqueue(2, msg(1), Intent::MarkUnread, 0),
        Enqueued::Annihilated { earlier: 1 }
    );
    assert!(q.is_empty(), "the pair survived to become two round trips");
}

#[test]
fn enqueue_reports_what_it_did_for_the_journal_to_follow() {
    // #349: the journal rewrites or removes what a coalesce changed, so it needs the outcome,
    // and a kept intent's sequence rather than its identifier.
    let mut q = Queue::new();
    assert_eq!(
        q.enqueue(5, msg(1), Intent::Archive, 0),
        Enqueued::Kept { id: 5, sequence: 0 }
    );
    assert_eq!(
        q.enqueue(6, msg(1), Intent::MoveTo { folder: 7 }, 0),
        Enqueued::Replaced { survivor: 5 }
    );
    assert_eq!(q.entries()[0].intent, Intent::MoveTo { folder: 7 });
    assert_eq!(
        q.enqueue(7, msg(1), Intent::Flag, 0),
        Enqueued::Kept { id: 7, sequence: 1 }
    );
}

#[test]
fn intents_against_one_message_keep_their_order() {
    // Archive-then-move and move-then-archive are different outcomes, so the order is
    // preserved always — including through batching and retry.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.enqueue(2, msg(1), Intent::AddTag { name: "x".into() }, 0);
    let seqs: Vec<u64> = q.entries().iter().map(|e| e.sequence).collect();
    assert_eq!(seqs, vec![0, 1]);
}

#[test]
fn a_batch_never_contains_two_intents_for_one_message() {
    // The rule that pulls against batching, and the one that must win. Two intents for
    // one message in a batch is two operations the provider may apply in either order.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.enqueue(2, msg(1), Intent::AddTag { name: "x".into() }, 0);
    q.enqueue(3, msg(2), Intent::Archive, 0);
    let batch = q.next_batch(50);
    assert_eq!(
        batch.len(),
        2,
        "the batch collapsed two messages into one slot"
    );
    let messages: Vec<LocalId> = batch.iter().map(|q| q.message).collect();
    let mut unique = messages.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        messages.len(),
        unique.len(),
        "a message appeared twice in one batch"
    );
}

#[test]
fn a_batch_takes_the_earliest_intent_for_each_message() {
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.enqueue(2, msg(1), Intent::Flag, 0);
    let batch = q.next_batch(10);
    assert_eq!(batch[0].sequence, 0, "the later intent was issued first");
}

#[test]
fn a_batch_respects_the_declared_maximum() {
    let mut q = Queue::new();
    for i in 0..100u128 {
        q.enqueue(i, msg(i), Intent::Archive, 0);
    }
    assert_eq!(q.next_batch(20).len(), 20);
}

#[test]
fn restart_moves_everything_in_flight_to_reconciling() {
    // D-85: a request that went out and whose answer never came back is exactly this
    // situation, and inferring sent-versus-unsent at startup cannot be done correctly —
    // which is what the durable Issued marker buys.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.set_state(1, State::Issued);
    q.recover_after_restart();
    assert_eq!(q.entries()[0].state, State::Reconciling);
}

#[test]
fn a_later_intent_waits_behind_one_whose_outcome_is_not_known() {
    // #335, D-85's ordering: an undo's compensation issued while the archive it compensates
    // is still out would apply in whichever order the server chose.
    for unresolved in [State::Issued, State::Reconciling] {
        let mut q = Queue::new();
        q.enqueue(1, msg(1), Intent::Archive, 0);
        q.set_state(1, unresolved);
        q.enqueue(2, msg(1), Intent::MoveTo { folder: 7 }, 0);
        q.enqueue(3, msg(2), Intent::Flag, 0);
        let ids: Vec<u128> = q.next_batch(10).iter().map(|q| q.id).collect();
        assert_eq!(ids, vec![3], "{unresolved:?}: the later intent overtook it");
    }
}

#[test]
fn a_reconciled_intent_goes_out_again_ahead_of_what_followed_it() {
    // D-85: `Reconciling` leaves to `Pending` once server state is established, and the
    // per-message order then puts it first, so it is re-issued before the later intent is.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.set_state(1, State::Reconciling);
    q.enqueue(2, msg(1), Intent::MoveTo { folder: 7 }, 0);
    assert!(q.next_batch(10).is_empty());
    assert_eq!(q.reconcile(), 1);
    assert_eq!(q.next_batch(10)[0].id, 1);
    assert_eq!(q.reconcile(), 0, "nothing was left reconciling");
}

#[test]
fn an_intent_a_request_carried_never_coalesces_with_a_later_one() {
    // #335: a reconciled intent may already have applied, so the server is not where it
    // started. Collapsing read-then-unread would send nothing, and the unread would be lost.
    for (first, later) in [
        (Intent::MarkRead, Intent::MarkUnread),
        (Intent::MarkRead, Intent::MarkRead),
        (Intent::Archive, Intent::MoveTo { folder: 7 }),
    ] {
        let mut q = Queue::new();
        q.enqueue(1, msg(1), first.clone(), 0);
        assert!(q.mark_issued(1));
        assert_eq!(q.entries()[0].attempts, 1);
        q.set_state(1, State::Reconciling);
        assert_eq!(q.reconcile(), 1);
        assert_eq!(
            q.enqueue(2, msg(1), later.clone(), 0),
            Enqueued::Kept { id: 2, sequence: 1 }
        );
        let queued: Vec<(u128, Intent)> = q
            .entries()
            .iter()
            .map(|e| (e.id, e.intent.clone()))
            .collect();
        assert_eq!(queued, vec![(1, first), (2, later)]);
        assert_eq!(q.next_batch(10)[0].id, 1, "the earlier one goes out first");
    }
}

#[test]
fn an_intent_restored_with_an_attempt_never_coalesces_either() {
    // The attempt count is journalled with the Issued marker, so a restart keeps the rule.
    let mut q = Queue::new();
    q.restore([Restored {
        id: 1,
        undo_group: None,
        message: msg(1),
        intent: Intent::Flag,
        recognised: true,
        state: State::Pending,
        attempts: 1,
        created_millis: 0,
        expires_millis: 1,
        sequence: 0,
    }]);
    q.enqueue(2, msg(1), Intent::Unflag, 0);
    assert_eq!(
        q.len(),
        2,
        "the unflag annihilated a flag that may have applied"
    );
}

#[test]
fn an_intent_expires_on_elapsed_time_rather_than_attempts() {
    // "An intent that failed twice in a week offline and one that failed two hundred
    // times in a minute are not the same situation."
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);

    let ms = L17_INTENT_EXPIRY.as_millis() as u64;
    assert!(q.expire(ms - 1).is_empty(), "expired before L-17");
    assert_eq!(q.expire(ms), vec![1]);
    assert_eq!(q.entries()[0].state, State::Expired);
}

#[test]
fn an_expired_intent_is_neither_dropped_nor_retried_forever() {
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.expire(L17_INTENT_EXPIRY.as_millis() as u64);
    assert_eq!(q.len(), 1, "the intent was dropped");
    assert!(
        q.next_batch(10).is_empty(),
        "an expired intent was reissued"
    );
    assert!(q.entries()[0].state.needs_attention());
}

#[test]
fn an_expired_or_quarantined_intent_retires_its_overlay() {
    // So the base state shows through, and the user is told which intent stopped rather
    // than seeing a local state nothing will ever make true.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    assert!(q.overlay().covers(msg(1)));

    q.expire(L17_INTENT_EXPIRY.as_millis() as u64);
    assert!(
        !q.overlay().covers(msg(1)),
        "an expired intent still hid the message"
    );

    let mut q2 = Queue::new();
    q2.enqueue(2, msg(2), Intent::AddTag { name: "x".into() }, 0);
    q2.quarantine(2);
    assert!(!q2.overlay().covers(msg(2)));
}

#[test]
fn a_quarantined_intent_is_never_executed_and_never_discarded() {
    // NFR-48. Held, visible under FR-34, and executable by a later build or a restored
    // capability.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::AddTag { name: "x".into() }, 0);
    assert!(q.quarantine(1));
    assert_eq!(q.len(), 1, "quarantining discarded the intent");
    assert!(
        q.next_batch(10).is_empty(),
        "a quarantined intent was issued"
    );
}

#[test]
fn the_overlay_is_rebuilt_from_the_queue_rather_than_stored_beside_the_base() {
    // What makes D-74's crash window self-correcting: an intent enqueued whose effect
    // was never applied is recovered by rebuilding, because the overlay is *derived*.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.enqueue(2, msg(2), Intent::Flag, 0);
    let overlay = Overlay::rebuild(q.entries());
    assert!(overlay.covers(msg(1)) && overlay.covers(msg(2)));
    assert_eq!(overlay.for_message(msg(1)), &[Intent::Archive]);
    assert!(overlay.for_message(msg(99)).is_empty());
}

#[test]
fn the_overlay_presents_intents_in_issue_order() {
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Flag, 0);
    q.enqueue(2, msg(1), Intent::AddTag { name: "x".into() }, 0);
    assert_eq!(
        q.overlay().for_message(msg(1)),
        &[Intent::Flag, Intent::AddTag { name: "x".into() }]
    );
}

#[test]
fn a_settled_intent_stops_covering_the_message() {
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.set_state(1, State::Settled);
    assert!(!q.overlay().covers(msg(1)));
    q.collect_settled();
    assert!(q.is_empty());
}

#[test]
fn an_applied_intent_overlays_its_message_until_the_confirming_delta() {
    // #329: the base learns of an applied intent only from the next delta, so retiring
    // the overlay at the settle shows the server's old state for the whole gap.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    assert!(q.confirm(1));
    assert!(q.is_empty(), "an applied intent is still counted as queued");
    assert!(
        q.next_batch(10).is_empty(),
        "an applied intent was reissued"
    );
    assert_eq!(q.overlay().for_message(msg(1)), &[Intent::Archive]);
    assert!(
        q.overlay().unsettled(msg(1)).is_empty(),
        "an applied intent read as one that may still fail"
    );

    assert_eq!(q.retire_confirmed(), 1);
    assert!(!q.overlay().covers(msg(1)));
    assert!(!q.confirm(1), "an intent no longer queued was confirmed");
}

#[test]
fn an_applied_intent_stands_before_what_was_enqueued_after_it() {
    // The last intent decides, so the order an applied intent and a later pending one
    // overlay in is the order they were made — an undo after an applied archive wins.
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::MarkRead, 0);
    q.confirm(1);
    q.enqueue(2, msg(1), Intent::MarkUnread, 0);
    assert_eq!(q.len(), 1, "the later intent coalesced with an applied one");
    let overlay = q.overlay();
    assert_eq!(
        overlay.for_message(msg(1)),
        &[Intent::MarkRead, Intent::MarkUnread]
    );
    assert_eq!(overlay.unsettled(msg(1)), &[Intent::MarkUnread]);
}

#[test]
fn an_intent_whose_request_is_out_does_not_expire() {
    // Its answer is on the way, and settles it or puts it back to be expired then.
    let ms = L17_INTENT_EXPIRY.as_millis() as u64;
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    q.enqueue(2, msg(2), Intent::Archive, 0);
    q.mark_issued(1);
    q.set_state(2, State::Reconciling);
    assert_eq!(q.expire(ms), vec![2]);
    q.set_state(1, State::Pending);
    assert_eq!(q.expire(ms), vec![1]);
}

#[test]
fn restarting_expiry_gives_what_is_in_play_the_whole_period_and_revives_nothing() {
    let ms = L17_INTENT_EXPIRY.as_millis() as u64;
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    assert_eq!(q.expire(ms), vec![1]);
    q.enqueue(2, msg(2), Intent::Archive, 0);
    q.restart_expiry(3 * ms);
    assert!(q.expire(4 * ms - 1).is_empty());
    assert_eq!(q.expire(4 * ms), vec![2]);
    assert!(q.entries().iter().all(|e| e.state == State::Expired));
}

#[test]
fn a_gesture_that_replaces_a_pending_one_has_the_whole_period_of_its_own() {
    let ms = L17_INTENT_EXPIRY.as_millis() as u64;
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::MoveTo { folder: 1 }, 0);
    q.enqueue(2, msg(1), Intent::MoveTo { folder: 2 }, ms - 1);
    assert_eq!(q.len(), 1);
    assert!(q.expire(ms).is_empty(), "expired on the first move's clock");
    assert_eq!(q.expire(2 * ms - 1), vec![1]);
}

#[test]
fn a_retried_intent_is_the_latest_gesture_against_its_message() {
    // #406: archived, expired, moved elsewhere meanwhile, then the archive asked for again.
    let ms = L17_INTENT_EXPIRY.as_millis() as u64;
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Archive, 0);
    assert_eq!(q.expire(ms), vec![1]);
    q.enqueue(2, msg(1), Intent::MoveTo { folder: 4 }, ms);
    assert!(q.retry(1, 2 * ms - 1));
    assert_eq!(q.next_batch(10)[0].id, 2, "the retry overtook the move");
    let overlay = q.overlay();
    assert_eq!(
        overlay.for_message(msg(1)),
        &[Intent::MoveTo { folder: 4 }, Intent::Archive],
        "the list shows another order than the server is sent"
    );
    // The whole of L-17 again: the move runs out and the retry does not.
    assert_eq!(q.expire(3 * ms - 2), vec![2]);
    assert_eq!(q.expire(3 * ms - 1), vec![1]);
    // And what is enqueued next sorts after it.
    q.enqueue(3, msg(1), Intent::Flag, 3 * ms);
    let sequences: Vec<u64> = q.entries().iter().map(|e| e.sequence).collect();
    assert_eq!(sequences, [1, 2, 3]);
}

#[test]
fn a_retried_intent_no_request_carried_never_coalesces() {
    // The message was flagged by something else while this flag was expired. Cancelling the
    // retry against the unflag would send nothing, and leave it flagged.
    let ms = L17_INTENT_EXPIRY.as_millis() as u64;
    let mut q = Queue::new();
    q.enqueue(1, msg(1), Intent::Flag, 0);
    q.expire(ms);
    assert!(q.retry(1, ms));
    q.enqueue(2, msg(1), Intent::Unflag, ms);
    assert_eq!(q.len(), 2, "the unflag was never sent");
}

#[test]
fn only_a_stopped_intent_is_retried_or_dismissed() {
    for (state, stopped) in [
        (State::Pending, false),
        (State::Issued, false),
        (State::Reconciling, false),
        (State::Quarantined, true),
        (State::Expired, true),
    ] {
        let mut q = Queue::new();
        q.enqueue(1, msg(1), Intent::Archive, 0);
        q.set_state(1, state);
        assert_eq!(q.retried(1, 5).is_some(), stopped, "{state:?}");
        assert_eq!(q.retry(1, 5), stopped, "{state:?}");
        q.set_state(1, state);
        assert_eq!(q.dismiss(1), stopped, "{state:?}");
        assert_eq!(q.is_empty(), stopped, "{state:?}");
        assert!(!q.retry(9, 5) && !q.dismiss(9), "no such intent");
    }
}

#[test]
fn an_unrecognised_intent_is_dismissed_but_never_retried_or_named() {
    let mut q = Queue::new();
    q.restore([Restored {
        id: 1,
        undo_group: None,
        message: msg(1),
        intent: Intent::Archive,
        recognised: false,
        state: State::Quarantined,
        attempts: 0,
        created_millis: 0,
        expires_millis: 1,
        sequence: 0,
    }]);
    assert_eq!(q.entries()[0].operation(), crate::intent::UNRECOGNISED);
    assert!(!q.retry(1, 0), "the placeholder archive was put in play");
    assert!(q.dismiss(1));
}

#[test]
fn a_revision_stands_until_what_is_pending_may_have_changed() {
    // D-152: a long read keeps the overlay for as long as this answers the same, so a change
    // that left it alone would be drawn over with what was pending before.
    let mut q = Queue::new();
    let mut seen = vec![q.revision()];
    let mut moved = |q: &Queue, what: &str| {
        assert_eq!(q.revision(), q.revision(), "asking changed it");
        assert!(!seen.contains(&q.revision()), "{what} went unnoticed");
        seen.push(q.revision());
    };
    q.enqueue(1, msg(1), Intent::MarkRead, 0);
    moved(&q, "an intent queued");
    q.enqueue(2, msg(1), Intent::MarkUnread, 0);
    moved(&q, "an intent cancelled");
    q.enqueue(3, msg(2), Intent::Flag, 0);
    q.set_state(3, State::Expired);
    moved(&q, "an intent expired");
    q.set_state(3, State::Pending);
    q.confirm(3);
    moved(&q, "an intent applied");
    q.retire_confirmed();
    moved(&q, "an applied intent retired");

    // Another queue put in this one's place is never taken for it, though the same was done
    // to both.
    let mut other = Queue::new();
    other.enqueue(1, msg(1), Intent::MarkRead, 0);
    moved(&other, "another queue");
}
