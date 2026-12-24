//! A live account over the recorded corpus: added, synced, read, mutated and flushed.

use super::*;

// ---------------------------------------------------------------------------
// A live account, driven the whole way: added, folders enumerated, backfilled,
// delta-synced, read, mutated and flushed.
//
// The account is backed by D-65's fixture corpus rather than by a socket. That
// is the point rather than a compromise: `docs/build/verification.md` puts the
// harness in P0 **before the adapters it tests**, because it makes a provider's
// behaviour assertable "against servers nobody has" — and every property below
// is one nobody can arrange against a real account on demand.
// ---------------------------------------------------------------------------

#[test]
fn an_account_can_be_added_synced_and_read_without_a_person_touching_a_pointer() {
    // FR-24's claim, taken at its word: a keyboard-complete application is one that can be
    // driven with no UI automation at all.
    let mut cmds = live();
    cmds.extend(["folders mail", "sync mail", "list mail"]);
    let out = session(&cmds);
    // The inbox, its one tab, sent, trash and spam.
    assert!(out.contains("5 discovered"), "{out}");
    assert!(out.contains("A receipt"), "{out}");
}

#[test]
fn an_inbox_tab_is_a_place_listed_before_the_inbox() {
    // The provider lists a category label before `INBOX`, and the newsletter carries one
    // beside `INBOX` (#298). The walk still lands it in the inbox, and the tab is a folder of
    // its own rather than a tag.
    let mut cmds = live();
    cmds.extend(["folders mail", "sync mail", "list mail"]);
    let out = session(&cmds);
    let tab = out.find("CATEGORY_UPDATES").expect("the tab is a folder");
    let inbox = out.find("use=Inbox").expect("an inbox");
    assert!(tab < inbox, "{out}");
    assert!(out.contains("3 inserted"), "{out}");
    assert!(out.contains("A newsletter"), "{out}");
}

#[test]
fn only_the_inbox_is_watched_when_an_account_is_added() {
    // FR-43: a discovered folder is discovered, not adopted. The inbox is the exception,
    // because an account whose inbox is not watched shows nothing.
    let mut cmds = live();
    cmds.push("folders mail");
    let out = session(&cmds);
    let watched = out.lines().filter(|l| l.contains("watched")).count();
    assert_eq!(watched, 1, "{out}");
    assert!(
        out.lines()
            .any(|l| l.contains("INBOX") && l.contains("watched")),
        "{out}"
    );
}

#[test]
fn a_backfill_discovers_and_only_a_delta_delivers() {
    // FR-23 defines new mail as delivered-and-unread at that moment, and it cannot be
    // reconstructed afterwards without a resync NFR-18 forbids. A backfill that counted as
    // delivery would announce the user's whole mailbox the first time they added an account.
    let mut cmds = live();
    cmds.extend(["sync mail", "sync mail"]);
    let out = session(&cmds);
    let delivered: Vec<&str> = out
        .lines()
        .filter(|l| l.contains("delivered — FR-23"))
        .collect();
    assert_eq!(delivered.len(), 2, "{out}");
    assert!(
        delivered[0].starts_with("0 delivered"),
        "the backfill announced the whole mailbox: {}",
        delivered[0]
    );
    assert!(
        delivered[1].starts_with("1 delivered"),
        "the delta delivered nothing: {}",
        delivered[1]
    );
}

#[test]
fn a_delta_applies_an_arrival_a_flag_change_and_a_departure_in_one_turn() {
    let mut cmds = live();
    cmds.extend(["sync mail", "sync mail", "list mail"]);
    let out = session(&cmds);
    assert!(out.contains("1 inserted, 1 updated, 1 removed"), "{out}");
    let after = out.rsplit("delivered — FR-23").next().unwrap();
    assert!(
        after.contains("Something new"),
        "the arrival is not listed: {out}"
    );
    assert!(
        !after.contains("Re: A receipt"),
        "a message that left the folder is still listed: {out}"
    );
}

#[test]
fn a_second_sync_over_a_quiet_delta_changes_nothing() {
    // Reapplication is safe, which is the property D-82 leans on when it takes the cursor
    // before the walk — and records as the weak point of that choice.
    let mut cmds = live();
    cmds.extend(["sync mail", "sync mail", "sync mail", "list mail"]);
    let out = session(&cmds);
    let turns: Vec<&str> = out.lines().filter(|l| l.contains("inserted,")).collect();
    assert_eq!(turns.len(), 3, "{out}");
    assert!(
        turns[2].starts_with("0 inserted, 0 updated, 0 removed"),
        "the third sync was not quiet: {}",
        turns[2]
    );
}

#[test]
fn the_body_view_receives_no_external_scheme_in_any_fetching_position() {
    // I2, end to end. Every fetching position is rewritten inside stage 3 — including one a
    // filter rule would condemn, because the verdict is the broker's at request time and
    // FR-8's allowlist changes without the message changing.
    let mut cmds = live();
    cmds.extend(["sync mail", "body #1"]);
    let out = session(&cmds);
    let document = out.lines().last().unwrap_or_default();
    assert!(document.contains("sift-resource:/"), "{document}");
    assert!(
        !document.contains("src=\"https://"),
        "an external scheme survived a fetching position: {document}"
    );
}

#[test]
fn a_link_keeps_its_real_address_because_a_link_is_not_a_fetch() {
    // Navigation never happens in place, and it happens on an explicit confirmation. A link
    // rewritten to the internal scheme would be a link Sift could not honestly display.
    let mut cmds = live();
    cmds.extend(["sync mail", "body #1"]);
    let out = session(&cmds);
    let document = out.lines().last().unwrap_or_default();
    assert!(
        document.contains("href=\"https://example.test/read\""),
        "{document}"
    );
}

#[test]
fn with_no_filter_engine_loaded_every_remote_fetch_is_refused() {
    // D-10: an absent authority denies. It does not fall through to the backstop, and it
    // does not reload forty megabytes in response to a pressure signal.
    let mut cmds = live();
    cmds.extend(["sync mail", "body #1"]);
    let out = session(&cmds);
    // Every position, and every one of them refused. The pair is the assertion: a document
    // reporting "0 fetching positions, 0 withheld" would pass a check for the absence of
    // "allowed" while proving nothing at all.
    let line = out
        .lines()
        .find(|l| l.contains("fetching position(s)"))
        .unwrap_or_else(|| panic!("{out}"));
    let counts: Vec<u32> = line
        .split_whitespace()
        .filter_map(|w| w.parse().ok())
        .collect();
    assert!(counts[0] > 0, "there is something to refuse: {line}");
    assert_eq!(counts[0], counts[1], "all of them were refused: {line}");
}

#[test]
fn rendering_a_body_does_not_fetch_the_attachment() {
    // "Sift MUST NOT fetch whole messages" is a claim about requests. The fixture's message
    // carries a forty-megabyte attachment; the body view costs a few kilobytes.
    let mut cmds = live();
    cmds.extend(["sync mail", "body #1", "net mail"]);
    let out = session(&cmds);
    assert!(
        out.contains("stages: sanitize"),
        "the body did not render: {out}"
    );
    // The replay transport is not on anybody's data plan, so this asserts the shape of the
    // answer rather than a byte count — the count itself is asserted against the real
    // transport in `sift-http`.
    assert!(out.contains("sent 0  received 0"), "{out}");
}

#[test]
fn the_operation_this_provider_will_not_do_is_absent_rather_than_offered() {
    // The scope that permits an immediate permanent delete also authorizes sending, which
    // D-88 forbids requesting. docs/mail/mutations.md requires an unsupported operation be
    // *absent* rather than approximated, and the capability model is what makes that happen
    // without anybody writing a special case.
    let mut cmds = live();
    cmds.extend(["sync mail", "select #1", "actions"]);
    let out = session(&cmds);
    assert!(out.contains("message.archive"), "{out}");
    assert!(
        !out.contains("message.permanently-delete"),
        "an action the account cannot perform was offered: {out}"
    );
}

#[test]
fn a_mutation_goes_out_over_the_wire_and_settles() {
    let mut cmds = live();
    cmds.extend([
        "sync mail",
        // Writes are authorized explicitly, because a new account is watched-only. Every
        // test that reaches the wire says so out loud, which is the point of the default.
        "account writes mail on",
        "select #1",
        "do message.archive",
        "queue mail",
        "flush mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("archive  Pending"), "{out}");
    assert!(out.contains("1 issued: 1 applied"), "{out}");
    assert!(
        out.rsplit("1 issued")
            .next()
            .unwrap()
            .contains("queue empty"),
        "{out}"
    );
}

#[test]
fn a_delete_to_trash_hides_the_row_flushes_and_settles() {
    // FR-13 and FR-14 (#311): the row leaves at once, and the flush posts the message's own
    // trash endpoint — the only write this provider has for it.
    let mut cmds = live();
    cmds.extend([
        "sync mail",
        "account writes mail on",
        "list mail",
        "select #1",
        "do message.delete-to-trash",
        "list mail",
        "flush mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    let (before, after) = out
        .split_once("optimistic: yes")
        .unwrap_or_else(|| panic!("{out}"));
    let listed = |text: &str| text.lines().filter(|l| l.starts_with("mail  ")).count();
    assert_eq!(listed(after) + 1, listed(before), "{out}");
    assert!(out.contains("1 issued: 1 applied, 0 refused"), "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_junk_report_and_its_opposite_reach_the_wire_as_two_requests() {
    // FR-39 (#313): both inside one flush interval, and neither coalesced away — each is its
    // own label change, posted and applied.
    let mut cmds = live();
    cmds.extend([
        "sync mail",
        "account writes mail on",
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
fn undoing_a_junk_report_reports_not_junk() {
    // FR-15 and D-40 (#313): the compensation of a report is the opposite report, and the
    // row the report hid is listed again.
    let mut cmds = live();
    cmds.extend([
        "sync mail",
        "account writes mail on",
        "list mail",
        "select #1",
        "do message.report-junk",
        "list mail",
        "undo",
        "list mail",
        "flush mail",
        "flush mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    assert!(out.contains("undo `report-junk`"), "{out}");
    assert!(out.contains("report-not-junk enqueued"), "{out}");
    let (before, after) = out
        .split_once("optimistic: yes")
        .unwrap_or_else(|| panic!("{out}"));
    let (reported, undone) = after
        .split_once("reversed by compensation")
        .unwrap_or_else(|| panic!("{out}"));
    let listed = |text: &str| text.lines().filter(|l| l.starts_with("mail  ")).count();
    assert_eq!(listed(reported) + 1, listed(before), "{out}");
    let undone = undone.split(" issued: ").next().unwrap_or_default();
    assert_eq!(listed(undone), listed(before), "{out}");
    let applied = out
        .lines()
        .filter(|l| l.contains("1 issued: 1 applied, 0 refused"))
        .count();
    assert_eq!(applied, 2, "{out}");
    assert!(out.contains("(queue empty)"), "{out}");
}

#[test]
fn a_mutation_is_durably_enqueued_before_it_is_applied_optimistically() {
    // The failure model states it from both sides: an intent MUST be durably enqueued before
    // it is applied optimistically to local state, not after. The reverse would leave local
    // state saying a mutation happened with the queue not holding it.
    let mut cmds = live();
    cmds.extend(["sync mail", "select #1", "do message.archive", "list mail"]);
    let out = session(&cmds);
    let enqueued = out.find("enqueued").expect("nothing was enqueued");
    let optimistic = out.find("optimistic: yes").expect("nothing was optimistic");
    assert!(enqueued < optimistic, "{out}");
}

#[test]
fn a_restart_moves_what_was_in_flight_to_reconciling() {
    // What a crash leaves. A request that went out and whose answer never came back is
    // exactly this, and inferring sent-versus-unsent at startup cannot be done correctly.
    let mut cmds = live();
    cmds.extend([
        "sync mail",
        "select #1",
        "do message.mark-read",
        "restart mail",
        "queue mail",
    ]);
    let out = session(&cmds);
    // Nothing had been issued, so nothing reconciles — which is the honest answer and the
    // one that proves the transition is driven by the durable marker rather than by age.
    assert!(out.contains("0 intent(s) moved to Reconciling"), "{out}");
}

#[test]
fn a_folder_can_be_taken_out_of_the_watched_set_without_losing_its_place() {
    // An unwatched folder is deliberately not a seventh folder state: it stops being
    // scheduled and its stored state is retained, so re-watching does not restart from
    // Unsynced.
    let mut cmds = live();
    cmds.extend([
        "sync mail",
        "watch mail INBOX off",
        "sync mail",
        "watch mail INBOX on",
        "list mail",
    ]);
    let out = session(&cmds);
    assert!(
        out.contains("its state is kept, so re-watching resumes"),
        "{out}"
    );
    assert!(
        out.contains("A receipt"),
        "unwatching lost the folder's mail: {out}"
    );
}

#[test]
fn the_subject_a_sender_wrote_is_normalized_before_anything_shows_it() {
    // NFR-54 and D-100: bidi controls are isolated rather than stripped, so a subject
    // containing an override cannot reorder the row around it.
    let mut cmds = live();
    cmds.extend(["sync mail", "list mail"]);
    let out = session(&cmds);
    let row = out
        .lines()
        .find(|l| l.contains("A receipt"))
        .expect("no row");
    assert!(
        row.contains('\u{2068}') && row.contains('\u{2069}'),
        "the subject crossed unisolated: {row:?}"
    );
}

#[test]
fn an_account_with_no_provider_behind_it_still_drives_the_queue() {
    // The capability-shape account. It is not a mock of an adapter — it is a real store and
    // a real queue with nothing behind them, which is what the planner tests need.
    let out = session(&[
        "account add shape rich",
        "account writes shape on",
        "ingest shape A message",
        "select #1",
        "do message.archive",
        "flush shape --leave-in-flight",
        "restart shape",
        "queue shape",
    ]);
    assert!(out.contains("1 intent(s) moved to Reconciling"), "{out}");
}
