//! The read-only posture, and authorizing writes.

use super::*;

// ---------------------------------------------------------------------------
// The read-only posture: a mailbox can be connected, synced, read and triaged
// before anything is authorized to change it.
// ---------------------------------------------------------------------------

#[test]
fn a_new_account_is_watched_and_not_written_to() {
    // The default, and the reason for it: connecting a real mailbox should not, by itself,
    // authorize anything to alter it. Everything a person can see still works — this is not
    // a read-only *mode* that disables triage, it is a queue that is not yet allowed to
    // drain.
    let mut cmds = live();
    cmds.extend([
        "folders mail",
        "sync mail",
        "select #1",
        "do message.archive",
        "flush mail",
    ]);
    let out = session(&cmds);
    assert!(
        out.contains("optimistic: yes"),
        "the gesture still applied: {out}"
    );
    assert!(out.contains("0 issued"), "{out}");
    assert!(out.contains("held"), "{out}");
    assert!(
        !out.contains("1 applied"),
        "a write reached the provider without authorization:\n{out}"
    );
}

#[test]
fn a_held_intent_is_kept_rather_than_dropped() {
    // The queue is the thing that must not lose a gesture. Holding is not discarding, and a
    // held intent stays visible and stays in the order it was made.
    let mut cmds = live();
    cmds.extend([
        "folders mail",
        "sync mail",
        "select #1",
        "do message.archive",
        "flush mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("archive  Pending"), "{out}");
}

#[test]
fn authorizing_writes_lets_the_held_queue_drain() {
    // And the other half: the authorization is what releases it, and what was held goes out
    // in the order it was made rather than being re-derived from current state.
    let mut cmds = live();
    cmds.extend([
        "folders mail",
        "sync mail",
        "select #1",
        "do message.archive",
        "flush mail",
        "account writes mail on",
        "flush mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("0 issued"), "{out}");
    let after = out.rsplit("may now be changed").next().unwrap_or("");
    assert!(after.contains("1 issued: 1 applied"), "{out}");
}

#[test]
fn withdrawing_authorization_stops_the_next_flush() {
    // A person who turns it back off must see it take effect on anything not yet issued.
    let mut cmds = live();
    cmds.extend([
        "folders mail",
        "sync mail",
        "account writes mail on",
        "account writes mail off",
        "select #1",
        "do message.archive",
        "flush mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("0 issued"), "{out}");
    assert!(out.contains("watched only"), "{out}");
}

#[test]
fn what_authorization_grants_is_stated_in_the_terms_it_grants_it_in() {
    // FR-4 requires removal to say what is lost "in those terms"; the same standard applies
    // to the gesture that authorizes writing to somebody's mail. Naming the operations is
    // what makes the consent informed, and permanent deletion is not among them.
    let out = session(&["account add-replayed mail", "account writes mail on"]);
    for granted in [
        "archive",
        "move",
        "flag",
        "label",
        "mark read",
        "report junk",
        "Trash",
    ] {
        assert!(out.contains(granted), "`{granted}` was not stated:\n{out}");
    }
    assert!(
        !out.to_lowercase().contains("permanently delete"),
        "authorization claimed a power the provider does not give it:\n{out}"
    );
}
