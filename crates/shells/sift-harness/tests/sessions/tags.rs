//! Tags chosen from what is there, and a move undone, on replayed Gmail and JMAP (#312).

use super::*;

/// The Gmail corpus whose `A receipt` carries `Receipts` until the delta, synced once and
/// writable, with `A receipt` selected.
fn tagged() -> Vec<&'static str> {
    vec![
        "account add-replayed mail gmail-tagged",
        "window open",
        "sync mail",
        "account writes mail on",
        "select #3",
    ]
}

/// What each `tags` call printed, in order: one list per call, opened by its count line.
fn tag_lists(out: &str) -> Vec<Vec<&str>> {
    let mut lists: Vec<Vec<&str>> = Vec::new();
    for line in out.lines() {
        if line.starts_with("-- ") && line.ends_with(" tag(s)") {
            lists.push(Vec::new());
        } else if let (Some(name), Some(list)) = (line.strip_prefix("tag  "), lists.last_mut()) {
            list.push(name);
        }
    }
    lists
}

#[test]
fn a_selection_lists_the_tags_its_message_carries_by_name() {
    let mut cmds = tagged();
    cmds.extend(["tags", "tags mail"]);
    let out = session(&cmds);
    assert_eq!(
        tag_lists(&out),
        [["\u{2068}Receipts\u{2069}"], ["\u{2068}Receipts\u{2069}"]],
        "{out}"
    );
}

#[test]
fn a_removed_tag_leaves_at_once_settles_and_stays_gone_after_the_next_sync() {
    // FR-37 and D-51: gone from the offer before any round trip, the flush applies it, and
    // the delta that refetches the message reports it gone at the provider.
    let mut cmds = tagged();
    cmds.extend([
        "tags",
        "do message.remove-tag Receipts",
        "tags",
        "flush mail",
        "sync mail",
        "tags",
        "tags mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert_eq!(
        tag_lists(&out),
        [vec!["\u{2068}Receipts\u{2069}"], vec![], vec![], vec![],],
        "{out}"
    );
    assert!(out.contains("1 issued: 1 applied, 0 refused"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_gmail_move_to_a_second_folder_is_undone_back_into_the_inbox() {
    // FR-13 and FR-15: the row leaves the inbox at once, the flush applies the move, and the
    // undo's move back is flushed too. Folder 2 is the inbox and folder 1 the inbox tab.
    let mut cmds = tagged();
    cmds.extend([
        "folder-list mail",
        "do message.move-to-folder 1",
        "list mail --folder 2",
        "flush mail",
        "undo",
        "flush mail",
        "list mail --folder 2",
        "tags",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("  2    Inbox    "), "{out}");
    // A category tab is one of the provider's own folders, with no FR-5 role (#285).
    assert!(
        out.contains("  1    std      \u{2068}CATEGORY_UPDATES"),
        "{out}"
    );
    assert_moved_and_back(&out, "A receipt");
    // The move left the user label where it was.
    assert_eq!(
        tag_lists(&out).last().map(Vec::as_slice),
        Some(&["\u{2068}Receipts\u{2069}"][..]),
        "{out}"
    );
}

#[test]
fn a_jmap_move_to_a_second_folder_is_undone_back_into_the_inbox() {
    // The corpus answers only `mailboxIds: {i: true}` for the move and `{a: true}` for its
    // undo. Folder 5 is the inbox and folder 1 `Projects`.
    let out = session(&[
        "account add-replayed mail jmap",
        "window open",
        "sync mail",
        "sync mail",
        "account writes mail on",
        "folder-list mail",
        "select #1",
        "do message.move-to-folder 1",
        "list mail --folder 5",
        "flush mail",
        "undo",
        "flush mail",
        "list mail --folder 5",
        "queue mail",
    ]);
    assert!(out.contains("  5    Inbox    "), "{out}");
    assert!(out.contains("  1    -        \u{2068}Projects"), "{out}");
    assert_moved_and_back(&out, "Something new");
}

/// The inbox listing after the move lacks `subject`, the one after the undo has it, and both
/// flushes applied with nothing left queued.
fn assert_moved_and_back(out: &str, subject: &str) {
    // Isolated as a row draws it, so `A receipt` is not found inside `Re: A receipt`.
    let subject = format!("\u{2068}{subject}\u{2069}");
    let subject = subject.as_str();
    assert!(out.contains("move-to enqueued"), "{out}");
    let flushes: Vec<_> = out.lines().filter(|l| l.contains(" issued: ")).collect();
    assert_eq!(
        flushes,
        [
            "1 issued: 1 applied, 0 refused, 0 deferred, 0 reconciling, 0 quarantined",
            "1 issued: 1 applied, 0 refused, 0 deferred, 0 reconciling, 0 quarantined",
        ],
        "{out}"
    );
    let (moved, undone) = out
        .split_once("reversed by compensation")
        .unwrap_or_else(|| panic!("no undo:\n{out}"));
    let moved = moved.rsplit("optimistic: yes").next().unwrap_or_default();
    assert!(!moved.contains(subject), "still in the inbox:\n{out}");
    let back = undone.rsplit(" issued: ").next().unwrap_or_default();
    assert!(back.contains(subject), "not back in the inbox:\n{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}
