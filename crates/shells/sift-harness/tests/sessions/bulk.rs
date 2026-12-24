//! FR-17's bulk triage at a size that takes several batches, on a replayed Gmail and a
//! replayed JMAP inbox of a hundred and twenty messages (#317).
//!
//! One wheel fire drains the whole selection in back-to-back batches of the declared mutation
//! size — fifty on both, so ⌈120 / 50⌉ = 3 — and the undo is one gesture drained the same way.

use super::*;

const CORPORA: [&str; 2] = ["gmail-bulk", "jmap-bulk"];

/// What one fire's drain sends for a hundred and twenty intents.
const DRAINED: &str = "batches: 50 50 20";

/// `select #1 … #120`, every row of the bulk inbox.
fn everything() -> String {
    let rows: Vec<String> = (1..=120).map(|n| format!("#{n}")).collect();
    format!("select {}", rows.join(" "))
}

/// The bulk inbox, synced and writable, with every message selected, then `action`.
fn bulk(corpus: &str, action: &str, then: &[&str]) -> String {
    let add = format!("account add-replayed mail {corpus}");
    let select = everything();
    let mut cmds = vec![
        add.as_str(),
        "window open",
        "sync mail",
        "sync mail",
        "account writes mail on",
        select.as_str(),
        action,
    ];
    cmds.extend(then);
    session(&cmds)
}

#[test]
fn one_fire_drains_a_bulk_archive_and_one_more_drains_its_undo() {
    for corpus in CORPORA {
        let out = bulk(
            corpus,
            "do message.archive",
            &["wheel mail", "undo", "wheel mail", "queue mail"],
        );
        assert_eq!(
            out.matches("archive enqueued").count(),
            120,
            "{corpus}\n{out}"
        );
        assert!(out.contains("over 120 message(s)"), "{corpus}\n{out}");
        assert_eq!(out.matches(DRAINED).count(), 2, "{corpus}\n{out}");
        assert_eq!(
            out.matches("wheel: 1 flushed, 0 failed, 0 notice(s)")
                .count(),
            2,
            "{corpus}\n{out}"
        );
        assert!(out.contains("(queue empty)"), "{corpus}\n{out}");
    }
}

#[test]
fn every_bulk_action_drains_in_one_fire() {
    for corpus in CORPORA {
        for action in [
            "do message.mark-read",
            "do message.flag",
            "do message.add-tag Receipts",
            "do message.report-junk",
        ] {
            let out = bulk(corpus, action, &["wheel mail", "queue mail"]);
            assert!(out.contains(DRAINED), "{corpus} {action}\n{out}");
            assert!(out.contains("(queue empty)"), "{corpus} {action}\n{out}");
        }
    }
}

#[test]
fn a_bulk_move_drains_in_one_fire() {
    // The folder is the one each corpus lists as its trash, which neither inbox's messages are
    // in: a move with somewhere to go.
    for corpus in CORPORA {
        let listed = session(&[
            &format!("account add-replayed mail {corpus}"),
            "sync mail",
            "folder-list mail",
        ]);
        let trash = listed
            .lines()
            .find(|l| l.split_whitespace().nth(1) == Some("Trash"))
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or_else(|| panic!("{corpus}: no trash listed\n{listed}"))
            .to_owned();
        let out = bulk(
            corpus,
            &format!("do message.move-to-folder {trash}"),
            &["wheel mail", "queue mail"],
        );
        assert!(out.contains(DRAINED), "{corpus}\n{out}");
        assert!(out.contains("(queue empty)"), "{corpus}\n{out}");
    }
}

#[test]
fn every_hit_of_a_search_is_one_gesture_in_declared_batches_and_one_undo() {
    // #294: Select All over the results of a query matching all hundred and twenty — more than
    // `search` shows — archives every one in batches of the declared fifty, one undo brings
    // every one back the same way, and permanent delete is never offered over them.
    for corpus in CORPORA {
        let out = bulk(
            corpus,
            "select --every-hit bulk",
            &[
                "actions",
                "do message.permanently-delete",
                "do message.archive",
                "wheel mail",
                "undo",
                "wheel mail",
                "queue mail",
            ],
        );
        assert!(
            out.contains("120 selected, every hit of a search"),
            "{corpus}\n{out}"
        );
        assert!(
            !out.lines()
                .any(|l| l.trim() == "message.permanently-delete"),
            "{corpus}: offered over every hit\n{out}"
        );
        assert!(
            out.contains("it cannot be undone, so it is not offered over several search results"),
            "{corpus}\n{out}"
        );
        assert_eq!(
            out.matches("archive enqueued").count(),
            120,
            "{corpus}\n{out}"
        );
        assert!(out.contains("over 120 message(s)"), "{corpus}\n{out}");
        assert_eq!(out.matches(DRAINED).count(), 2, "{corpus}\n{out}");
        assert!(out.contains("(queue empty)"), "{corpus}\n{out}");
    }
}

#[test]
fn a_throttle_partway_leaves_the_rest_pending_and_the_next_fire_honours_its_delay() {
    // D-87: the second batch is throttled for an hour. The first settled, the throttled fifty
    // are pending again beside the twenty never issued, and a fire inside the hour sends
    // nothing.
    for corpus in CORPORA {
        let out = bulk(
            &format!("{corpus}-throttled"),
            "do message.archive",
            &["wheel mail", "queue mail", "wheel mail", "flush mail"],
        );
        let (first, after) = out
            .split_once("batches: 50 50\n")
            .unwrap_or_else(|| panic!("{corpus}\n{out}"));
        assert!(!first.contains("batches:"), "{corpus}\n{out}");
        assert_eq!(
            after.matches("archive  Pending").count(),
            70,
            "{corpus}\n{out}"
        );
        assert!(!after.contains("batches:"), "{corpus}\n{out}");
        assert!(
            after.contains("wheel: 0 flushed, 0 failed"),
            "{corpus}\n{out}"
        );
        assert!(after.contains("0 issued: 0 applied"), "{corpus}\n{out}");
        assert!(
            after.contains("a deadline on the wheel, never a sleep"),
            "{corpus}\n{out}"
        );
    }
}
