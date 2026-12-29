//! What becomes of a change and the opposite one after it, before either is sent (#483, D-86).

use super::*;

/// Each state gesture with the one opposite to it, and the tag either names.
pub(super) const PAIRS: [(&str, &str, Option<&str>); 6] = [
    ("message.mark-read", "message.mark-unread", None),
    ("message.mark-unread", "message.mark-read", None),
    ("message.flag", "message.unflag", None),
    ("message.unflag", "message.flag", None),
    ("message.add-tag", "message.remove-tag", Some("work")),
    ("message.remove-tag", "message.add-tag", Some("work")),
];

/// One message of `alpha`'s, selected, in the state that gives `first` something to change.
fn one_message(first: &str) -> (Session, LocalId) {
    let (mut session, selected) = two_accounts(1);
    let message = selected[0];
    session.app_mut().selection = vec![message];
    arrives(&mut session, "alpha", message, first, false);
    (session, message)
}

fn make(session: &mut Session, action: &str, tag: Option<&str>) {
    let gesture = session.invoke(action, tag, false, 1_000).expect("made");
    assert_eq!(gesture.enqueued.len(), 1, "{action}");
}

/// The name of the intent `action` builds.
fn intent(action: &str) -> &str {
    action.trim_start_matches("message.")
}

/// Send the change `alpha` queued last, with no answer yet.
fn send_last(session: &mut Session) -> u128 {
    let queue = &mut session.app_mut().account("alpha").expect("open").queue;
    let id = queue.entries().last().expect("queued").id;
    assert!(queue.mark_issued(id));
    id
}

#[test]
fn the_later_of_two_opposite_changes_is_sent_where_a_sync_moved_the_state_between_them() {
    // The first asked for what the server has since come to by itself, so without the second the
    // message stays as the person last did not want it.
    for (first, second, tag) in PAIRS {
        for undone in [false, true] {
            let (mut session, message) = one_message(first);
            make(&mut session, first, tag);
            arrives(&mut session, "alpha", message, first, true);
            if undone {
                session.undo_last(2_000).expect("undone");
            } else {
                make(&mut session, second, tag);
            }
            assert_eq!(
                queued(&mut session, "alpha"),
                agreed(&[intent(second)]),
                "{first}, undone: {undone}"
            );
        }
    }
}

#[test]
fn an_undo_before_a_flush_sends_nothing_where_the_state_is_as_it_was() {
    // D-86's saving. A change to another tag that is on its way says nothing of this one.
    for (first, _, tag) in PAIRS {
        let (mut session, _) = one_message(first);
        make(&mut session, "message.add-tag", Some("home"));
        send_last(&mut session);
        make(&mut session, first, tag);
        session.undo_last(2_000).expect("undone");
        assert_eq!(
            queued(&mut session, "alpha"),
            agreed(&["add-tag"]),
            "{first}"
        );
    }
}

#[test]
fn the_last_of_several_opposite_changes_outlives_one_already_sent() {
    // The store cannot say what a request that is out, or one applied since the last sync, has
    // made of the server. Whatever becomes of it, the last change is the one that stands.
    for (first, second, tag) in PAIRS {
        for applied in [false, true] {
            let (mut session, _) = one_message(first);
            make(&mut session, first, tag);
            let sent = send_last(&mut session);
            if applied {
                let queue = &mut session.app_mut().account("alpha").expect("open").queue;
                assert!(queue.confirm(sent));
            }
            for (action, what) in [(second, "2nd"), (first, "3rd"), (second, "4th")] {
                make(&mut session, action, tag);
                let entries = held(&mut session, "alpha");
                let last = entries.last().map(|(_, name)| *name);
                assert_eq!(
                    (last, entries.len()),
                    (Some(intent(action)), if applied { 1 } else { 2 }),
                    "{first}, applied: {applied}, {what}"
                );
            }
        }
    }
}

#[test]
fn a_change_repeated_after_its_opposite_is_sent_again_if_the_first_is_refused() {
    let (mut session, _) = one_message("message.flag");
    make(&mut session, "message.flag", None);
    let sent = send_last(&mut session);
    make(&mut session, "message.unflag", None);
    make(&mut session, "message.flag", None);
    let queue = &mut session.app_mut().account("alpha").expect("open").queue;
    assert!(queue.set_state(sent, sift_mutations::intent::State::Settled));
    queue.collect_settled();
    let left = held(&mut session, "alpha");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].1, "flag");
}

#[test]
fn a_sent_change_to_the_same_tag_in_another_case_counts() {
    // The two names are one tag here, so the add that is out would leave the tag on.
    let (mut session, _) = one_message("message.add-tag");
    make(&mut session, "message.add-tag", Some("Work"));
    send_last(&mut session);
    for action in ["message.remove-tag", "message.add-tag"] {
        make(&mut session, action, Some("work"));
    }
    make(&mut session, "message.remove-tag", Some("work"));
    let entries = held(&mut session, "alpha");
    let names: Vec<&str> = entries.iter().map(|(_, name)| *name).collect();
    assert_eq!(names, ["add-tag", "remove-tag"]);
}
