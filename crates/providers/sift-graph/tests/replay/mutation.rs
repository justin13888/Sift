//! Mutations per element, the D-44 move, and the whole run from add to flush.

use super::*;

// ---------------------------------------------------------------------------
// 6. Mutations: every intent pinned to the element it sends, outcomes per element.
// ---------------------------------------------------------------------------

fn mutation(message: &str, operation: Operation) -> WireMutation {
    WireMutation {
        message: id(message),
        intent_id: 7,
        operation,
    }
}

/// Answer every element of the next batch with the same status.
fn all(r: &mut Replay, count: usize, code: u16) {
    let items: Vec<(usize, u16, serde_json::Value)> = (0..count)
        .map(|i| (i, code, serde_json::json!({})))
        .collect();
    r.on("POST", BATCH, &batch_answer(&items));
}

/// The whole of FR-13, with the exact element each one sends.
///
/// Read this as the answer to "what will Sift do to my mailbox". Two entries are worth pausing
/// on: junk reporting makes **no request at all**, because the stable API has no report call
/// and a move is not one; and nothing anywhere reaches a send, reply or forward.
#[test]
fn every_intent_makes_exactly_the_request_it_should_and_no_other() {
    type Expected = Option<(&'static str, &'static str, serde_json::Value)>;
    let expected: Vec<(&str, Operation, Expected)> = vec![
        (
            "archive",
            Operation::Archive,
            Some((
                "POST",
                "/me/messages/m1/move",
                serde_json::json!({"destinationId":"archive"}),
            )),
        ),
        (
            "delete-to-trash",
            Operation::DeleteToTrash,
            Some((
                "POST",
                "/me/messages/m1/move",
                serde_json::json!({"destinationId":"deleteditems"}),
            )),
        ),
        (
            "permanently-delete",
            Operation::PermanentlyDelete,
            Some((
                "POST",
                "/me/messages/m1/permanentDelete",
                serde_json::Value::Null,
            )),
        ),
        (
            "move-to",
            Operation::MoveTo(RemoteFolderId("AAMk-projects".into())),
            Some((
                "POST",
                "/me/messages/m1/move",
                serde_json::json!({"destinationId":"AAMk-projects"}),
            )),
        ),
        (
            "mark-read",
            Operation::SetRead(true),
            Some((
                "PATCH",
                "/me/messages/m1",
                serde_json::json!({"isRead":true}),
            )),
        ),
        (
            "mark-unread",
            Operation::SetRead(false),
            Some((
                "PATCH",
                "/me/messages/m1",
                serde_json::json!({"isRead":false}),
            )),
        ),
        (
            "flag",
            Operation::SetFlagged(true),
            Some((
                "PATCH",
                "/me/messages/m1",
                serde_json::json!({"flag":{"flagStatus":"flagged"}}),
            )),
        ),
        (
            "unflag",
            Operation::SetFlagged(false),
            Some((
                "PATCH",
                "/me/messages/m1",
                serde_json::json!({"flag":{"flagStatus":"notFlagged"}}),
            )),
        ),
        ("report-junk", Operation::ReportJunk, None),
        ("report-not-junk", Operation::ReportNotJunk, None),
    ];
    for (name, operation, call) in expected {
        let mut r = Replay::new();
        all(&mut r, 1, 200);
        let g = graph(r);
        let outcomes = g.apply(&[mutation("m1", operation)]).unwrap();
        let sent = batches_sent(&g);
        match call {
            Some((method, url, body)) => {
                assert_eq!(outcomes, [MutationOutcome::Applied], "`{name}`");
                assert_eq!(sent.len(), 1, "`{name}` sent {} batches", sent.len());
                assert_eq!(
                    sent[0],
                    vec![(method.to_owned(), url.to_owned(), body)],
                    "`{name}` did not send what it should"
                );
            }
            None => {
                assert_eq!(outcomes, [MutationOutcome::Refused], "`{name}`");
                assert!(sent.is_empty(), "`{name}` put something on the wire");
            }
        }
    }
}

#[test]
fn a_tag_change_reads_the_categories_and_restates_them_whole() {
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (0, 200, serde_json::json!({"categories":["Receipts"]})),
            (
                1,
                200,
                serde_json::json!({"categories":["Receipts","Travel"]}),
            ),
        ]),
    );
    all(&mut r, 2, 200);
    let g = graph(r);
    let outcomes = g
        .apply(&[
            mutation("m1", Operation::AddTag("Travel".into())),
            mutation("m2", Operation::RemoveTag("Receipts".into())),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Applied, MutationOutcome::Applied]
    );
    let sent = batches_sent(&g);
    assert_eq!(sent.len(), 2, "the read and the write are one batch each");
    assert_eq!(sent[0][0].1, "/me/messages/m1?$select=categories");
    assert_eq!(
        sent[1][0],
        (
            "PATCH".to_owned(),
            "/me/messages/m1".to_owned(),
            serde_json::json!({"categories":["Receipts","Travel"]})
        )
    );
    assert_eq!(
        sent[1][1].2,
        serde_json::json!({"categories":["Travel"]}),
        "removing one category dropped another"
    );
}

#[test]
fn a_tag_already_in_the_state_asked_for_succeeds_without_a_write() {
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (0, 200, serde_json::json!({"categories":["Receipts"]})),
            (1, 200, serde_json::json!({"categories":[]})),
        ]),
    );
    let g = graph(r);
    let outcomes = g
        .apply(&[
            mutation("m1", Operation::AddTag("Receipts".into())),
            mutation("m2", Operation::RemoveTag("Receipts".into())),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Applied, MutationOutcome::Applied]
    );
    assert_eq!(batches_sent(&g).len(), 1, "a no-op was written");
}

#[test]
fn a_tag_whose_categories_could_not_be_read_is_settled_without_a_write() {
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (
                0,
                404,
                serde_json::json!({"error":{"code":"ErrorItemNotFound","message":"x"}}),
            ),
            (1, 503, serde_json::json!({})),
            // Element 2 is not answered at all.
        ]),
    );
    let g = graph(r);
    let outcomes = g
        .apply(&[
            mutation("m1", Operation::AddTag("Travel".into())),
            mutation("m2", Operation::RemoveTag("Receipts".into())),
            mutation("m3", Operation::AddTag("Travel".into())),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [
            MutationOutcome::Refused,
            MutationOutcome::Transient,
            MutationOutcome::Transient,
        ]
    );
    // Restating a category list that was never read would overwrite what is there.
    assert_eq!(batches_sent(&g).len(), 1, "a tag was written unread");
}

#[test]
fn a_tag_name_past_l15_is_refused_without_asking() {
    let g = graph(Replay::new());
    let long = "x".repeat(10_000);
    let outcomes = g.apply(&[mutation("m1", Operation::AddTag(long))]).unwrap();
    assert_eq!(outcomes, [MutationOutcome::Refused]);
    assert!(g.transport().performed.is_empty());
}

/// #404: what is settled or refused here is no evidence that the server is there. A batch that
/// carries anything besides is.
#[test]
fn what_is_settled_without_a_request_is_not_counted_as_answered() {
    let mut r = Replay::new();
    all(&mut r, 1, 200);
    let g = graph(r);
    let long = || mutation("m1", Operation::AddTag("x".repeat(10_000)));
    g.apply(&[long(), mutation("m2", Operation::ReportJunk)])
        .unwrap();
    g.search(&[SearchTerm::Word("--".into())], 50).unwrap();
    g.fetch_part(&id("m1"), "no-such-part").unwrap_err();
    assert_eq!(g.answers(), 0);

    g.apply(&[long(), mutation("m2", Operation::Archive)])
        .unwrap();
    assert_eq!(g.answers(), 1);
}

#[test]
fn a_batch_that_half_succeeds_is_resolved_per_element() {
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (3, 503, serde_json::json!({})),
            (0, 201, serde_json::json!({"id":"new-id"})),
            (
                1,
                404,
                serde_json::json!({"error":{"code":"ErrorItemNotFound","message":"x"}}),
            ),
            (2, 429, serde_json::json!({})),
            // Element 4 is not answered at all.
        ]),
    );
    let g = graph(r);
    let outcomes = g
        .apply(&[
            mutation("m1", Operation::Archive),
            mutation("m2", Operation::Archive),
            mutation("m3", Operation::SetRead(true)),
            mutation("m4", Operation::SetFlagged(true)),
            mutation("m5", Operation::DeleteToTrash),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [
            MutationOutcome::Applied,
            // Gone from under this identifier — deleted, or already moved and renamed.
            MutationOutcome::Refused,
            MutationOutcome::Transient,
            MutationOutcome::Transient,
            // Sent and never answered: D-85's Reconciling, not a blind replay.
            MutationOutcome::Unknown,
        ]
    );
}

#[test]
fn a_batch_whose_answer_never_came_back_is_unknown_rather_than_failed() {
    let mut r = Replay::new();
    r.fail_nth("POST", BATCH, 0, TransportError::Unknown(Stage::FirstByte));
    let g = graph(r);
    let error = g.apply(&[mutation("m1", Operation::Archive)]).unwrap_err();
    assert_eq!(g.classify(&error), Failure::Unknown);
}

#[test]
fn a_later_chunk_that_fails_does_not_discard_the_outcomes_of_one_already_applied() {
    let batch: Vec<WireMutation> = (0..25)
        .map(|i| mutation(&format!("m{i}"), Operation::Archive))
        .collect();
    let mut r = Replay::new();
    all(&mut r, 20, 201);
    r.fail_nth("POST", BATCH, 1, TransportError::Unknown(Stage::FirstByte));
    let g = graph(r);
    let outcomes = g.apply(&batch).unwrap();
    assert!(
        outcomes[..20]
            .iter()
            .all(|o| *o == MutationOutcome::Applied)
    );
    assert!(
        outcomes[20..]
            .iter()
            .all(|o| *o == MutationOutcome::Unknown)
    );
}

#[test]
fn nothing_in_the_intent_set_can_reach_a_send_reply_or_forward() {
    let every = [
        Operation::Archive,
        Operation::DeleteToTrash,
        Operation::PermanentlyDelete,
        Operation::MoveTo(RemoteFolderId("AAMk-projects".into())),
        Operation::SetRead(true),
        Operation::SetFlagged(true),
        Operation::AddTag("Travel".into()),
        Operation::RemoveTag("Receipts".into()),
        Operation::ReportJunk,
        Operation::ReportNotJunk,
    ];
    let batch: Vec<WireMutation> = every
        .iter()
        .enumerate()
        .map(|(i, o)| mutation(&format!("m{i}"), o.clone()))
        .collect();
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (0, 200, serde_json::json!({"categories":[]})),
            (1, 200, serde_json::json!({"categories":["Receipts"]})),
        ]),
    );
    all(&mut r, 8, 200);
    let g = graph(r);
    let _ = g.apply(&batch).unwrap();
    let mut urls: Vec<String> = wire_log(&g);
    urls.extend(batches_sent(&g).into_iter().flatten().map(|(_, u, _)| u));
    for url in urls {
        let lower = url.to_ascii_lowercase();
        for word in ["send", "reply", "forward", "createreply", "createforward"] {
            assert!(!lower.contains(word), "`{url}` reached the wire");
        }
    }
}

// ---------------------------------------------------------------------------
// 8. The move — D-44, and the case where merging wrongly is data loss.
// ---------------------------------------------------------------------------

/// D-44's corroboration, as the store makes it: over the originator, the origination date,
/// the subject and the reference chain. Written out here because the digest itself lives with
/// the store, which this crate may not depend on — what is under test is that the adapter
/// hands the join everything it needs, and that the rule resolves ambiguity to distinct
/// messages.
fn corroborates(a: &Envelope, b: &Envelope) -> bool {
    a.from == b.from
        && a.origination_date_millis == b.origination_date_millis
        && a.subject == b.subject
        && a.references == b.references
}

/// A local message, as the store would hold it: its identity, and the envelope it last had.
#[derive(Debug, Clone)]
struct Held {
    local: u128,
    remote: RemoteMessageId,
    envelope: Envelope,
}

#[test]
fn an_ambiguous_move_leaves_two_messages_rather_than_guessing() {
    let mut r = Replay::new();
    // Before: two deliveries of one message in one conversation — a list and a direct copy,
    // same `Message-ID`, same sender, same date, same subject — and one ordinary message.
    r.on("POST", BATCH, ENVELOPES_BEFORE_MOVE);
    // The user moves all three to the archive. The inbox reports three departures; the archive
    // reports three arrivals under identifiers nobody has seen.
    r.on(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        INBOX_MOVED_OUT,
    );
    r.on(
        "GET",
        "/v1.0/me/mailFolders/AAMk-archive/messages/delta?$deltatoken=round1",
        ARCHIVE_MOVED_IN,
    );
    r.on("POST", BATCH, ENVELOPES_AFTER_MOVE);
    let g = graph(r);

    let before = g
        .fetch_envelopes(&[id("AAMk-d1"), id("AAMk-d2"), id("AAMk-u1")])
        .unwrap();
    let mut held: Vec<Held> = before
        .into_iter()
        .enumerate()
        .map(|(i, envelope)| Held {
            local: 100 + i as u128,
            remote: envelope.id.clone(),
            envelope,
        })
        .collect();
    let identities_before: Vec<u128> = held.iter().map(|h| h.local).collect();

    let out_of_inbox = g.delta(&inbox(), Some(&live_cursor())).unwrap();
    let archive_cursor = Position {
        live: true,
        link: "/v1.0/me/mailFolders/AAMk-archive/messages/delta?$deltatoken=round1".into(),
    }
    .encode();
    let into_archive = g.delta(&archive(), Some(&archive_cursor)).unwrap();

    let departed_ids: Vec<RemoteMessageId> = out_of_inbox
        .changes
        .iter()
        .filter_map(|c| match c {
            Change::Removed { id } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(departed_ids.len(), 3);
    let mut arrived_ids: Vec<RemoteMessageId> = into_archive
        .changes
        .iter()
        .filter_map(|c| match c {
            Change::Present { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    arrived_ids.dedup();
    let arrivals = g.fetch_envelopes(&arrived_ids).unwrap();
    assert_eq!(arrivals.len(), 3);

    let departed: Vec<Held> = held
        .iter()
        .filter(|h| departed_ids.contains(&h.remote))
        .cloned()
        .collect();
    held.retain(|h| !departed_ids.contains(&h.remote));

    let mut next_local = 200u128;
    let mut outcomes = Vec::new();
    for arrival in &arrivals {
        let candidates: Vec<Departed<'_>> = departed
            .iter()
            .map(|d| Departed {
                message: d.local,
                conversation: d.envelope.thread_id.as_deref(),
                internet_message_id: d.envelope.internet_message_id.as_deref(),
                corroborated: corroborates(&d.envelope, arrival),
            })
            .collect();
        let outcome = rejoin(arrival, &candidates);
        let local = match outcome {
            MoveOutcome::Rejoined { message } => message,
            MoveOutcome::DeleteAndArrival => {
                next_local += 1;
                next_local
            }
        };
        outcomes.push((arrival.id.clone(), outcome));
        held.push(Held {
            local,
            remote: arrival.id.clone(),
            envelope: arrival.clone(),
        });
    }

    // The unambiguous move keeps its identity — the shell's selection survives it.
    let invoice = held.iter().find(|h| h.remote == id("AAMk-n-u1")).unwrap();
    assert_eq!(invoice.local, identities_before[2]);

    // The duplicates were each corroborated by **both** departures. Choosing one would be a
    // guess, and a wrong guess is an archive applied to the wrong message.
    let duplicates: Vec<&Held> = held
        .iter()
        .filter(|h| h.envelope.thread_id.as_deref() == Some("conv-dup"))
        .collect();
    assert_eq!(duplicates.len(), 2, "an ambiguous move merged two messages");
    assert_ne!(duplicates[0].local, duplicates[1].local);
    for duplicate in &duplicates {
        assert!(
            !identities_before.contains(&duplicate.local),
            "an ambiguous arrival inherited an identity it could not prove was its own"
        );
    }
    for (remote, outcome) in &outcomes {
        if remote.0.starts_with("AAMk-n-d") {
            assert_eq!(*outcome, MoveOutcome::DeleteAndArrival);
        }
    }
    assert_eq!(held.len(), 3, "a message was lost or invented by the move");
}

// ---------------------------------------------------------------------------
// 9. The whole of it: add, backfill, go live, triage, flush.
// ---------------------------------------------------------------------------

#[test]
fn an_account_is_added_backfilled_kept_live_and_triaged_through_the_harness() {
    let mut r = Replay::new();
    with_folders(&mut r);
    // The batch endpoint answers in the order the session asks: well-known names, the two
    // backfill pages' envelopes, the live page's envelope, then the flush.
    r.on("POST", BATCH, WELL_KNOWN);
    r.on("POST", BATCH, ENVELOPES_1);
    r.on("POST", BATCH, ENVELOPES_2);
    r.on("POST", BATCH, ENVELOPES_LIVE);
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (0, 201, serde_json::json!({"id":"AAMk-m2-archived"})),
            (1, 200, serde_json::json!({})),
        ]),
    );
    r.on("GET", &start(&inbox()), DELTA_1);
    r.on("GET", &format!("{DELTA_BASE}?$skiptoken=page2"), DELTA_2);
    r.on(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        DELTA_LIVE,
    );
    let g = graph(r);

    // Add: the folders, and which of them is the inbox — found by name, not by display name.
    let folders = g.enumerate_folders().unwrap();
    let inbox_folder = folders
        .iter()
        .find(|f| f.special_use == Some(SpecialUse::Inbox))
        .unwrap();
    assert_eq!(inbox_folder.id, inbox());

    // Backfill, page by page, fetching only what each page names.
    let mut held: Vec<Envelope> = Vec::new();
    let mut cursor: Option<Cursor> = None;
    loop {
        let page = g.delta(&inbox_folder.id, cursor.as_ref()).unwrap();
        let wanted: Vec<RemoteMessageId> = page
            .changes
            .iter()
            .filter_map(|c| match c {
                Change::Present { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        held.extend(g.fetch_envelopes(&wanted).unwrap());
        cursor = Some(page.next);
        if !page.more {
            break;
        }
    }
    assert_eq!(held.len(), 3);

    // Live: one arrival, one departure.
    let live = g.delta(&inbox_folder.id, cursor.as_ref()).unwrap();
    let mut arrived: Vec<RemoteMessageId> = Vec::new();
    for change in &live.changes {
        match change {
            Change::Present { id, provenance } => {
                assert_eq!(*provenance, Provenance::Delivered);
                arrived.push(id.clone());
            }
            Change::Removed { id } => held.retain(|e| e.id != *id),
            Change::FlagsChanged { .. } => {}
        }
    }
    arrived.dedup();
    held.extend(g.fetch_envelopes(&arrived).unwrap());
    let mut remaining: Vec<&str> = held.iter().map(|e| e.id.0.as_str()).collect();
    remaining.sort_unstable();
    assert_eq!(remaining, ["AAMk-m2", "AAMk-m3", "AAMk-m4"]);

    // Triage, then flush: archive one, mark another read, in one batch.
    let outcomes = g
        .apply(&[
            mutation("AAMk-m2", Operation::Archive),
            mutation("AAMk-m4", Operation::SetRead(true)),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Applied, MutationOutcome::Applied]
    );
    let flush = batches_sent(&g).pop().unwrap();
    assert_eq!(
        flush,
        vec![
            (
                "POST".to_owned(),
                "/me/messages/AAMk-m2/move".to_owned(),
                serde_json::json!({"destinationId":"archive"})
            ),
            (
                "PATCH".to_owned(),
                "/me/messages/AAMk-m4".to_owned(),
                serde_json::json!({"isRead":true})
            ),
        ]
    );
    // Nothing on the replay harness costs anybody's data plan.
    assert_eq!(g.wire_bytes(), (0, 0));
}
