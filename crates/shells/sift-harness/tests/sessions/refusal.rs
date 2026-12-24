//! D-38 (#316): a write the provider refused is announced, from the wheel's flush — how almost
//! every intent is sent — and D-110's write gate holds and releases on the wheel too.

use super::*;

/// A replayed account of `corpus`, synced through its walk and its delta, writes allowed.
fn refusing(corpus: &'static str) -> Vec<&'static str> {
    vec![
        match corpus {
            "gmail-refusing" => "account add-replayed mail gmail-refusing",
            _ => "account add-replayed mail jmap-refusing",
        },
        "window open",
        "sync mail",
        "sync mail",
        "account writes mail on",
    ]
}

/// The archive the server refused, sent by the wheel: the session reports the reconciliation
/// notice for that intent, the row is back, and the account's condition is unchanged.
fn a_refused_archive_is_announced_and_the_row_returns(corpus: &'static str) {
    let mut cmds = refusing(corpus);
    cmds.extend([
        "account condition mail",
        "select #1",
        "do message.archive",
        "list mail",
        "wheel mail",
        "list mail",
        "account condition mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    let (before, after) = out.split_once("wheel: ").unwrap_or_else(|| panic!("{out}"));
    let hidden = before.rsplit("optimistic: yes").next().unwrap_or_default();
    assert!(!hidden.contains("Something new"), "{out}");
    assert!(
        after.contains("notice: reconciliation-notice mail archive 1"),
        "no notice named what did not take effect:\n{out}"
    );
    assert!(
        after.contains("Something new"),
        "the row is not back:\n{out}"
    );
    let conditions: Vec<_> = out.lines().filter(|l| l.contains(" condition: ")).collect();
    assert_eq!(
        conditions,
        ["`mail` condition: healthy", "`mail` condition: healthy"],
        "{out}"
    );
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_gmail_write_refused_with_404_is_announced_from_the_wheel() {
    a_refused_archive_is_announced_and_the_row_returns("gmail-refusing");
}

#[test]
fn a_jmap_write_refused_as_forbidden_is_announced_from_the_wheel() {
    a_refused_archive_is_announced_and_the_row_returns("jmap-refusing");
}

#[test]
fn a_wheel_flush_that_applies_everything_announces_nothing() {
    let out = session(&[
        "account add-replayed mail jmap",
        "window open",
        "sync mail",
        "sync mail",
        "account writes mail on",
        "select #1",
        "do message.archive",
        "wheel mail",
    ]);
    assert!(
        out.contains("wheel: 1 flushed, 0 failed, 0 notice(s)"),
        "{out}"
    );
    assert!(!out.contains("notice: "), "{out}");
}

#[test]
fn on_jmap_the_wheel_holds_a_watched_queue_and_drains_it_once_writes_are_on() {
    // D-110 on the wheel: three gestures on a watched account are three `Pending` intents and
    // *Attention*; allowing writes lets one fire drain them as three batches back to back (#317),
    // one intent each because intents on one message go out in order; withdrawing it holds the
    // next.
    let out = session(&[
        "account add-replayed mail jmap",
        "window open",
        "sync mail",
        "sync mail",
        "select #1",
        "do message.unflag",
        "do message.mark-read",
        "do message.archive",
        "wheel mail",
        "queue mail",
        "account condition mail",
        "account writes mail on",
        "wheel mail",
        "wheel mail",
        "wheel mail",
        "queue mail",
        "account condition mail",
        "account writes mail off",
        "undo",
        "wheel mail",
        "queue mail",
        "account condition mail",
    ]);
    let (held, rest) = out
        .split_once("may now be changed")
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(held.matches("  Pending").count(), 3, "{out}");
    assert!(held.contains("wheel: 0 flushed"), "{out}");
    assert!(held.contains("`mail` condition: attention"), "{out}");
    let (drained, withdrawn) = rest
        .split_once("is watched only")
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        drained
            .matches("wheel: 1 flushed, 0 failed, 0 notice(s)")
            .count(),
        1,
        "{out}"
    );
    assert!(drained.contains("batches: 1 1 1"), "{out}");
    assert_eq!(drained.matches("wheel: 0 flushed").count(), 2, "{out}");
    assert!(drained.contains("(queue empty)"), "{out}");
    assert!(drained.contains("`mail` condition: healthy"), "{out}");
    assert!(withdrawn.contains("wheel: 0 flushed"), "{out}");
    assert_eq!(withdrawn.matches("  Pending").count(), 1, "{out}");
    assert!(withdrawn.contains("`mail` condition: attention"), "{out}");
}
