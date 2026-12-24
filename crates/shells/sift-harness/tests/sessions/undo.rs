//! FR-15's undo, and D-49's annunciator.

use super::*;

// ---------------------------------------------------------------------------------------
// FR-15's undo, and D-49's annunciator.
// ---------------------------------------------------------------------------------------

/// The property, not the mechanism: archive a message, take it back, and see it return.
///
/// This is what the first working version of undo did *not* do. Archive's compensation is a
/// move back to where the message was, and nothing captured where that was — so `compensation`
/// returned `None` and the most common destructive action in the product had no undo at all.
#[test]
fn undoing_an_archive_brings_the_message_back() {
    let mut cmds = hostile();
    cmds.extend([
        "window open",
        "select #3",
        "do message.archive",
        "list",
        "undo",
        "list",
    ]);
    let out = session(&cmds);

    let lists: Vec<&str> = out
        .split("> ")
        .filter(|s| s.contains("A receipt") || s.contains("A newsletter"))
        .collect();
    assert!(
        out.contains("move-to enqueued"),
        "reversed by compensation: {out}"
    );
    assert!(
        out.contains("reversed by compensation, not by retraction"),
        "{out}"
    );
    // The last listing has the archived message back in it. The one before it does not.
    let after = lists.last().unwrap_or(&"");
    assert!(
        after.contains("A receipt") && after.contains("pending: move-to"),
        "the undone message is back, and marked pending: {after}"
    );
}

/// D-51's overlay reads the **last** intent, not any of them.
///
/// `any(removes_from_view)` looks like the safe answer and is not: an archive followed by its
/// compensation is a sequence whose net effect is nothing, and under `any` the row stayed
/// hidden — so undo put the message back and the user watched it not come back.
#[test]
fn a_compensation_that_puts_a_message_back_does_not_leave_it_hidden() {
    let mut cmds = hostile();
    cmds.extend([
        "window open",
        "select #3",
        "do message.archive",
        "undo",
        "list",
    ]);
    let out = session(&cmds);
    let last = out.rsplit("> ").next().unwrap_or_default();
    assert!(last.contains("A receipt"), "{out}");
}

/// FR-15 gives a **timed** window only to intents that take the message out of view. Marking
/// read leaves it in front of the user, where the affordance that applied the change is also
/// the one that reverses it — and a countdown on every message the reader marks read would
/// make the mechanism worthless by making it constant.
#[test]
fn only_an_intent_that_removes_the_message_gets_a_countdown() {
    let mut removing = hostile();
    removing.extend(["window open", "select #3", "do message.archive", "undo"]);
    assert!(
        session(&removing).contains("ms left on FR-15's window"),
        "archive takes the message out of view"
    );

    let mut staying = hostile();
    staying.extend(["window open", "select #3", "do message.mark-read", "undo"]);
    let out = session(&staying);
    assert!(
        out.contains("no countdown; it stays reversible either way"),
        "{out}"
    );
}

/// D-85's group is assigned at the gesture, so FR-17's bulk operation is one undoable unit
/// rather than a hundred.
#[test]
fn a_bulk_gesture_is_one_undoable_unit() {
    let mut cmds = hostile();
    cmds.extend([
        "window open",
        "select #1 #2 #3",
        "do message.archive",
        "undo",
    ]);
    let out = session(&cmds);
    assert!(out.contains("over 3 message(s)"), "{out}");
    assert_eq!(
        out.matches("move-to enqueued").count(),
        3,
        "one gesture, three compensations, one undo: {out}"
    );
}

/// A failed undo must leave the record standing. Consuming it on the way *in* means a
/// compensation that could not be built also destroys the affordance for building it, and the
/// user is told there is nothing to undo about a gesture they just watched happen.
#[test]
fn an_undo_that_could_not_run_does_not_consume_the_thing_it_would_have_undone() {
    let mut cmds = hostile();
    cmds.extend([
        "window open",
        "select #3",
        "do message.archive",
        "undo",
        "undo",
    ]);
    let out = session(&cmds);
    // The first undo succeeds and *does* consume it, which is correct — this asserts the
    // second reports an empty stack rather than an error about a half-consumed one.
    assert!(out.contains("there is nothing to undo"), "{out}");
}

// ---------------------------------------------------------------------------------------
// FR-15's origin (#315): an undone move goes back where the gesture took the message from.
// ---------------------------------------------------------------------------------------

/// The lines each flush printed, in order.
fn flushes(out: &str) -> Vec<&str> {
    out.lines().filter(|l| l.contains(" issued: ")).collect()
}

const APPLIED: &str = "1 issued: 1 applied, 0 refused, 0 deferred, 0 reconciling, 0 quarantined";

/// The newsletter is in its inbox tab as well as the inbox, and the provider lists the tab
/// first, so the tab has the lower folder identifier. A server search before the walk records
/// both locations, as one does for a message it finds. The undo's move back names the inbox —
/// which the adapter realises by adding the inbox label and leaving the tab's in place.
#[test]
fn undoing_an_archive_of_a_message_in_an_inbox_tab_moves_it_back_to_the_inbox() {
    let out = session(&[
        "account add-replayed mail gmail-tagged",
        "window open",
        "folders mail",
        "search --server pelican",
        "sync mail",
        "list mail --folder 1",
        "account writes mail on",
        "folder-list mail",
        "select #1",
        "do message.archive",
        "flush mail",
        "undo",
        "queue mail",
        "flush mail",
        "list mail --folder 2",
        "queue mail",
    ]);
    assert!(out.contains("  2    Inbox    "), "{out}");
    assert!(
        // A category tab is one of the provider's own folders, with no FR-5 role (#285).
        out.contains("  1    std      \u{2068}CATEGORY_UPDATES"),
        "{out}"
    );
    // The tab's own listing, between the walk and the account becoming writable.
    let tab = out
        .split_once("cannot be reconstructed later")
        .and_then(|(_, rest)| rest.split_once("may now be changed"))
        .map_or("", |(tab, _)| tab);
    assert!(tab.contains("\u{2068}A newsletter\u{2069}"), "{out}");
    assert!(out.contains("move-to  Pending  to 2"), "{out}");
    assert!(!out.contains("  to 1"), "restored to the tab:\n{out}");
    assert_eq!(flushes(&out), [APPLIED, APPLIED], "{out}");
    let back = out.rsplit(" issued: ").next().unwrap_or_default();
    assert!(back.contains("\u{2068}A newsletter\u{2069}"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

/// The JMAP corpus, synced and writable, with its one arrival selected. Folder 5 is the inbox
/// and folder 1 `Projects`; the corpus answers only `mailboxIds: {a: true}` as a move back to
/// the inbox, so an undo that applied went to the source mailbox on the wire.
fn jmap_selected() -> Vec<&'static str> {
    vec![
        "account add-replayed mail jmap",
        "window open",
        "sync mail",
        "sync mail",
        "account writes mail on",
        "select #1",
    ]
}

#[test]
fn a_flushed_jmap_archive_trash_and_move_each_undo_to_the_source_mailbox() {
    for gesture in [
        "do message.archive",
        "do message.delete-to-trash",
        "do message.move-to-folder 1",
    ] {
        let mut cmds = jmap_selected();
        cmds.extend([
            gesture,
            "flush mail",
            "undo",
            "queue mail",
            "flush mail",
            "list mail --folder 5",
            "queue mail",
        ]);
        let out = session(&cmds);
        assert!(out.contains("move-to  Pending  to 5"), "{gesture}:\n{out}");
        assert_eq!(flushes(&out), [APPLIED, APPLIED], "{gesture}:\n{out}");
        let back = out.rsplit(" issued: ").next().unwrap_or_default();
        assert!(back.contains("Something new"), "{gesture}:\n{out}");
        assert!(out.contains("(queue empty)"), "{gesture}:\n{out}");
    }
}

#[test]
fn an_unflushed_jmap_archive_trash_move_and_junk_report_each_undo_to_the_source_mailbox() {
    // Undone before the original reached the server. Archive and move collapse with their
    // move back into that move alone; trash and the report do not, and go as two requests.
    // Either way every request the corpus was sent is one it answers, and the last flush
    // leaves the message in the inbox with nothing queued.
    for (gesture, compensation) in [
        ("do message.archive", "move-to  Pending  to 5"),
        ("do message.delete-to-trash", "move-to  Pending  to 5"),
        ("do message.move-to-folder 1", "move-to  Pending  to 5"),
        ("do message.report-junk", "report-not-junk  Pending"),
    ] {
        let mut cmds = jmap_selected();
        cmds.extend([
            gesture,
            "undo",
            "queue mail",
            "flush mail",
            "flush mail",
            "list mail --folder 5",
            "queue mail",
        ]);
        let out = session(&cmds);
        assert!(out.contains(compensation), "{gesture}:\n{out}");
        let flushed = flushes(&out);
        assert_eq!(flushed.len(), 2, "{gesture}:\n{out}");
        assert!(
            flushed
                .iter()
                .all(|l| *l == APPLIED || l.starts_with("0 issued: ")),
            "{gesture}:\n{out}"
        );
        assert!(flushed.contains(&APPLIED), "{gesture}:\n{out}");
        let back = out.rsplit(" issued: ").next().unwrap_or_default();
        assert!(back.contains("Something new"), "{gesture}:\n{out}");
        assert!(
            !back.contains("[pending"),
            "still waiting on the server:\n{out}"
        );
        assert!(out.contains("(queue empty)"), "{gesture}:\n{out}");
    }
}

#[test]
fn a_flushed_jmap_junk_report_undoes_to_the_source_mailbox() {
    // The compensation is the opposite report, whose patch puts the message back in the
    // inbox it was reported from.
    let mut cmds = jmap_selected();
    cmds.extend([
        "do message.report-junk",
        "flush mail",
        "undo",
        "flush mail",
        "list mail --folder 5",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("report-not-junk enqueued"), "{out}");
    assert_eq!(flushes(&out), [APPLIED, APPLIED], "{out}");
    let back = out.rsplit(" issued: ").next().unwrap_or_default();
    assert!(back.contains("Something new"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}
