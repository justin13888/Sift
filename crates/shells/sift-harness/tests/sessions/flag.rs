//! Unflag on a message the server delivered flagged, on replayed Gmail and JMAP (#314).

use super::*;

/// The `row` line for `subject`, isolated as a row draws it, from the transcript `out`.
fn rows_of<'a>(out: &'a str, subject: &str) -> Vec<&'a str> {
    let subject = format!("subject=\u{2068}{subject}\u{2069}");
    out.lines().filter(|l| l.contains(&subject)).collect()
}

/// The row reads flagged as the server delivered it, unflagged at once after the gesture
/// and before any round trip, and the flush applies it with nothing left queued.
///
/// What the row reads once the intent has settled and before a delta confirms it is #329's,
/// so it is not asserted here.
fn assert_unflagged_and_settled(out: &str, subject: &str) {
    let rows = rows_of(out, subject);
    assert_eq!(rows.len(), 2, "{out}");
    assert!(
        rows[0].contains(" flagged=true "),
        "not delivered flagged:\n{out}"
    );
    assert!(out.contains(": unflag enqueued"), "{out}");
    assert!(out.contains("optimistic: yes"), "{out}");
    assert!(rows[1].contains(" flagged=false "), "still flagged:\n{out}");
    assert!(
        out.contains("1 issued: 1 applied, 0 refused, 0 deferred, 0 reconciling, 0 quarantined"),
        "{out}"
    );
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_gmail_message_delivered_starred_is_unflagged_at_once_and_the_flush_settles_it() {
    // FR-13, D-98. `A receipt` arrives unstarred, so unflag is absent over it; the
    // newsletter arrives starred.
    let out = session(&[
        "account add-replayed mail gmail",
        "window open",
        "sync mail",
        "account writes mail on",
        "select #3",
        "do message.unflag",
        "select #1",
        "row mail",
        "do message.unflag",
        "row mail",
        "flush mail",
        "queue mail",
    ]);
    assert!(
        out.contains("`message.unflag` is not available: nothing in the selection is flagged"),
        "{out}"
    );
    assert_unflagged_and_settled(&out, "A newsletter");
}

#[test]
fn a_jmap_message_delivered_flagged_is_unflagged_at_once_and_the_flush_settles_it() {
    // The corpus answers only `keywords/$flagged: null` on the arrival, so the flush applying
    // it is the patch being exactly that.
    let out = session(&[
        "account add-replayed mail jmap",
        "window open",
        "sync mail",
        "sync mail",
        "account writes mail on",
        "select #1",
        "row mail",
        "do message.unflag",
        "row mail",
        "flush mail",
        "queue mail",
    ]);
    assert_unflagged_and_settled(&out, "Something new");
}
