//! A replayed JMAP account, driven through the same commands as the Gmail one (#298).

use super::*;

/// The JMAP corpus, synced through its walk and its delta, writes allowed.
fn jmap() -> Vec<&'static str> {
    vec![
        "account add-replayed mail jmap",
        "window open",
        "sync mail",
        "sync mail",
        "account writes mail on",
    ]
}

#[test]
fn an_account_is_added_over_the_kind_a_session_names() {
    let out = session(&[
        "account add-replayed mail jmap",
        "account add-replayed other",
    ]);
    assert!(out.contains("added `mail` (replayed jmap)"), "{out}");
    // With no kind, as it always was.
    assert!(out.contains("added `other` (replayed)  id="), "{out}");
}

#[test]
fn a_corpus_the_register_does_not_have_is_refused_by_name() {
    let out = session(&["account add-replayed mail a-corpus-from-the-future", "list"]);
    assert!(
        out.contains("no recorded corpus `a-corpus-from-the-future`"),
        "{out}"
    );
    assert!(out.contains("jmap-without-roles"), "{out}");
    assert!(
        out.contains("(empty)"),
        "an account was added anyway:\n{out}"
    );
}

#[test]
fn a_jmap_account_syncs_its_walk_and_then_its_delta() {
    let mut cmds = jmap();
    cmds.push("list mail");
    let out = session(&cmds);
    assert!(out.contains("3 inserted, 0 updated, 0 removed"), "{out}");
    // One arrival, one message flagged, one moved to the archive.
    assert!(out.contains("1 inserted, 1 updated, 1 removed"), "{out}");
    assert!(out.contains("Something new"), "{out}");
    assert!(
        !out.contains("Re: A receipt"),
        "the message the delta archived is still listed:\n{out}"
    );
}

#[test]
fn a_jmap_delta_brings_a_held_message_s_flag_and_removed_tag_into_the_store() {
    // #331: the delta reports the newsletter updated and still in the inbox. It is held, so
    // only a refetch brings in what another client changed — flagged, and its tag removed.
    let out = session(&[
        "account add-replayed mail jmap",
        "window open",
        "sync mail",
        "list mail",
        "select #1",
        "tags",
        "sync mail",
        "list mail",
        "select #2",
        "tags",
        "row mail",
    ]);
    let (walked, delta) = out
        .split_once("1 inserted, 1 updated, 1 removed")
        .unwrap_or_else(|| panic!("{out}"));
    assert!(walked.contains("tag  \u{2068}Newsletters\u{2069}"), "{out}");
    assert!(delta.contains("-- 0 tag(s)"), "{out}");
    let newsletter = delta
        .lines()
        .find(|l| l.contains("subject=\u{2068}A newsletter\u{2069}"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(newsletter.contains("flagged=true"), "{out}");
    assert!(newsletter.contains("unread=false"), "{out}");
}

#[test]
fn a_jmap_archive_is_flushed_applied_and_undone() {
    let mut cmds = jmap();
    cmds.extend([
        "select #1",
        "do message.archive",
        "list mail",
        "flush mail",
        "undo",
        "flush mail",
        "list mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("optimistic: yes"), "{out}");
    let flushes: Vec<_> = out.lines().filter(|l| l.contains(" issued: ")).collect();
    assert_eq!(
        flushes,
        [
            "1 issued: 1 applied, 0 refused, 0 deferred, 0 reconciling, 0 quarantined",
            "1 issued: 1 applied, 0 refused, 0 deferred, 0 reconciling, 0 quarantined",
        ],
        "{out}"
    );
    // Hidden by the archive, and back after its undo.
    let (archived, undone) = out.split_once("reversed by compensation").expect("an undo");
    let archived = archived
        .rsplit("optimistic: yes")
        .next()
        .unwrap_or_default();
    assert!(!archived.contains("Something new"), "{out}");
    assert!(undone.contains("Something new"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_jmap_delete_to_trash_hides_the_row_flushes_and_settles() {
    // FR-13 and FR-14 (#311): the row leaves at once, and the flush moves it to the trash
    // role mailbox — the corpus answers only that exact patch.
    let mut cmds = jmap();
    cmds.extend([
        "select #1",
        "do message.delete-to-trash",
        "list mail",
        "flush mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    let hidden = out
        .split_once("optimistic: yes")
        .unwrap_or_else(|| panic!("{out}"))
        .1;
    assert!(!hidden.contains("Something new"), "{out}");
    assert!(out.contains("1 issued: 1 applied, 0 refused"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_jmap_permanent_delete_is_confirmed_and_stays_listed_until_it_is_issued() {
    // FR-14's one exception (#311): refused unconfirmed, never optimistic, and destroyed by
    // the flush — the corpus answers only a destroy of that one message.
    let mut cmds = jmap();
    cmds.extend([
        "select #1",
        "do message.permanently-delete",
        "do message.permanently-delete --confirmed",
        "list mail",
        "flush mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(
        out.contains("requires confirmation before it is issued"),
        "{out}"
    );
    let (_, before_flush) = out
        .split_once("optimistic: no")
        .unwrap_or_else(|| panic!("{out}"));
    let before_flush = before_flush.split(" issued: ").next().unwrap_or_default();
    assert!(
        before_flush.contains("Something new"),
        "hidden before the server destroyed it:\n{out}"
    );
    assert!(out.contains("1 issued: 1 applied, 0 refused"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_jmap_junk_report_and_its_opposite_reach_the_wire_as_two_requests() {
    // FR-39 (#313): both inside one flush interval, and neither coalesced away. The corpus
    // answers only the exact report patch and the exact not-junk patch, so each applied
    // flush is that request on the wire.
    let mut cmds = jmap();
    cmds.extend([
        "select #1",
        "do message.report-junk",
        "do message.report-not-junk",
        "queue mail",
        "flush mail",
        "flush mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("report-junk  Pending"), "{out}");
    assert!(out.contains("report-not-junk  Pending"), "{out}");
    let applied = out
        .lines()
        .filter(|l| l.contains("1 issued: 1 applied, 0 refused"))
        .count();
    assert_eq!(applied, 2, "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn undoing_a_jmap_junk_report_reports_not_junk() {
    // FR-15 and D-40 (#313): the compensation of a report is the opposite report, sent as its
    // own request after the first.
    let mut cmds = jmap();
    cmds.extend([
        "select #1",
        "do message.report-junk",
        "list mail",
        "undo",
        "flush mail",
        "flush mail",
        "list mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("undo `report-junk`"), "{out}");
    assert!(out.contains("report-not-junk enqueued"), "{out}");
    let (reported, undone) = out
        .split_once("reversed by compensation")
        .unwrap_or_else(|| panic!("{out}"));
    let reported = reported
        .rsplit("optimistic: yes")
        .next()
        .unwrap_or_default();
    assert!(!reported.contains("Something new"), "{out}");
    assert!(undone.contains("Something new"), "{out}");
    let applied = out
        .lines()
        .filter(|l| l.contains("1 issued: 1 applied, 0 refused"))
        .count();
    assert_eq!(applied, 2, "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn report_junk_is_not_offered_on_an_account_with_no_junk_mailbox() {
    // #332, FR-39 and D-98: a report has nowhere to move the message on an account with no
    // junk mailbox, which the adapter would refuse (#313), so the mailbox list refines the
    // account to no junk reporting and both of D-40's affordances are absent rather than
    // offered and refused — on this account only, and still after a restart reads the
    // declaration back from the store.
    let offered = |corpus: &str| {
        let add = format!("account add-replayed mail {corpus}");
        session(&[
            add.as_str(),
            "window open",
            "sync mail",
            "account writes mail on",
            "select #1",
            "actions",
            "do message.report-junk",
            "list mail",
            "queue mail",
            "restart mail",
            "select #1",
            "actions",
        ])
    };
    let out = offered("jmap-without-roles");
    assert!(!out.contains("  message.report-junk\n"), "{out}");
    assert!(!out.contains("  message.report-not-junk\n"), "{out}");
    assert!(
        out.contains("`message.report-junk` is not available: the account's declared capabilities"),
        "{out}"
    );
    assert!(!out.contains("optimistic: yes"), "{out}");
    assert!(out.contains("Re: A receipt"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
    // Everything else the selection had is still there.
    assert_eq!(
        out.matches("  message.delete-to-trash\n").count(),
        2,
        "{out}"
    );

    let out = offered("jmap");
    assert_eq!(out.matches("  message.report-junk\n").count(), 2, "{out}");
    assert!(out.contains("report-junk enqueued"), "{out}");
}

#[test]
fn archive_is_not_offered_on_an_account_with_no_archive_mailbox() {
    // #330 and D-98: the mailbox list leaves nowhere to archive to, so the account declares
    // no archive and the action is absent rather than offered and then refused — on this
    // account only, and still after a restart reads the declaration back from the store.
    let offered = |corpus: &str| {
        let add = format!("account add-replayed mail {corpus}");
        session(&[
            add.as_str(),
            "window open",
            "sync mail",
            "account writes mail on",
            "select #1",
            "actions",
            "do message.archive",
            "list mail",
            "queue mail",
            "restart mail",
            "select #1",
            "actions",
        ])
    };
    let out = offered("jmap-without-roles");
    assert!(!out.contains("  message.archive\n"), "{out}");
    assert!(
        out.contains("`message.archive` is not available: the account's declared capabilities"),
        "{out}"
    );
    assert!(!out.contains("optimistic: yes"), "{out}");
    assert!(out.contains("Re: A receipt"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
    // Everything else the selection had is still there.
    assert_eq!(
        out.matches("  message.delete-to-trash\n").count(),
        2,
        "{out}"
    );

    let out = offered("jmap");
    assert_eq!(out.matches("  message.archive\n").count(), 2, "{out}");
    assert!(out.contains("archive enqueued"), "{out}");
}

#[test]
fn the_variant_without_roles_is_selectable_and_lists_no_archive_or_junk_role() {
    let out = session(&[
        "account add-replayed mail jmap-without-roles",
        "sync mail",
        "folder-list mail",
    ]);
    assert!(
        out.contains("added `mail` (replayed jmap-without-roles)"),
        "{out}"
    );
    assert!(out.contains("3 inserted"), "{out}");
    let roles: Vec<&str> = out
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .collect();
    assert!(
        roles.contains(&"Inbox") && roles.contains(&"Trash"),
        "{out}"
    );
    assert!(
        !roles.contains(&"Archive") && !roles.contains(&"Spam"),
        "{out}"
    );
    assert!(
        out.contains("Archive") && out.contains("Junk Mail"),
        "{out}"
    );
}
