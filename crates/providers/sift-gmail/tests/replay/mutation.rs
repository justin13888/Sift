//! Mutations: each intent alone, then every intent pinned to the request it makes.

use super::*;

// ---------------------------------------------------------------------------
// 6. Mutations.
// ---------------------------------------------------------------------------

fn mutation(id: &str, operation: Operation) -> WireMutation {
    WireMutation {
        message: RemoteMessageId(id.into()),
        intent_id: 7,
        operation,
    }
}

fn modifying() -> Replay {
    let mut r = account();
    let answered = || Response {
        status: 204,
        headers: vec![],
        body: vec![],
    };
    r.respond("POST", &wire::batch_modify_target(), answered());
    for n in 0..8 {
        r.respond("POST", &single(&format!("m{n}")), answered());
    }
    r
}

/// The single-message label change for `id` (#346).
fn single(id: &str) -> String {
    wire::modify_target(&RemoteMessageId(id.into()))
}

fn sent_body(g: &Gmail<Replay>, target: &str) -> serde_json::Value {
    let replay = replay_of(g);
    let at = replay
        .performed
        .iter()
        .position(|e| e.target == target)
        .expect("the request was never made");
    serde_json::from_slice(&replay.bodies[at]).expect("the body was not JSON")
}

#[test]
fn archiving_is_removing_the_inbox_label_and_nothing_else() {
    let g = gmail(modifying());
    g.apply(&[mutation("m1", Operation::Archive)]).unwrap();
    let body = sent_body(&g, &single("m1"));
    assert_eq!(body["removeLabelIds"], serde_json::json!(["INBOX"]));
    assert_eq!(body["addLabelIds"], serde_json::json!([]));
    // The message is named by the path, not the body.
    assert_eq!(body.get("ids"), None);
}

#[test]
fn a_lone_label_change_is_the_single_message_call_and_never_the_batched_one() {
    // #346: the provider charges the batched call fifty quota units whatever it names and the
    // single-message call five. A lone archive or read toggle is the common case.
    let g = gmail(modifying());
    g.apply(&[mutation("m1", Operation::SetRead(true))])
        .unwrap();
    assert_eq!(replay_of(&g).count_of("POST", &single("m1")), 1);
    assert_eq!(
        replay_of(&g).count_of("POST", &wire::batch_modify_target()),
        0
    );
}

#[test]
fn a_move_leaves_the_system_locations_and_never_touches_a_classification() {
    // Category labels are the provider's own classification. Removing one would be Sift
    // undoing something nobody asked it to touch.
    let g = gmail(modifying());
    g.apply(&[mutation(
        "m1",
        Operation::MoveTo(RemoteFolderId("TRASH".into())),
    )])
    .unwrap();
    let body = sent_body(&g, &single("m1"));
    assert_eq!(body["addLabelIds"], serde_json::json!(["TRASH"]));
    assert_eq!(body["removeLabelIds"], serde_json::json!(["INBOX", "SPAM"]));
}

#[test]
fn a_move_of_a_message_carrying_a_user_label_keeps_the_label() {
    // #312: on a provider whose cardinality is one-or-more a move is not an untag. The move
    // names the target and the system places only, so `Receipts` (`Label_11`) stays put.
    let g = gmail(modifying());
    g.apply(&[mutation(
        "m1",
        Operation::MoveTo(RemoteFolderId("CATEGORY_UPDATES".into())),
    )])
    .unwrap();
    let body = sent_body(&g, &single("m1"));
    assert_eq!(body["addLabelIds"], serde_json::json!(["CATEGORY_UPDATES"]));
    let removed = body["removeLabelIds"].as_array().unwrap();
    assert!(
        !removed.iter().any(|l| l == "Label_11"),
        "the move untagged the message: {body}"
    );
    assert_eq!(
        body["removeLabelIds"],
        serde_json::json!(["INBOX", "SPAM", "TRASH"])
    );
}

#[test]
fn removing_a_tag_by_the_name_an_envelope_reported_sends_its_identifier() {
    // #312: the names a fetch reports are the names a removal resolves, including D-12's
    // residual system label, which is on the tag axis under its own name.
    for (name, id) in [("Receipts", "Label_11"), ("IMPORTANT", "IMPORTANT")] {
        let g = gmail(modifying());
        g.apply(&[mutation("m1", Operation::RemoveTag(name.into()))])
            .unwrap();
        assert_eq!(
            sent_body(&g, &single("m1"))["removeLabelIds"],
            serde_json::json!([id]),
            "{name}"
        );
    }
}

#[test]
fn reporting_junk_and_reporting_not_junk_are_opposites_rather_than_the_same_call_twice() {
    let g = gmail(modifying());
    g.apply(&[mutation("m1", Operation::ReportJunk)]).unwrap();
    let junk = sent_body(&g, &single("m1"));
    assert_eq!(junk["addLabelIds"], serde_json::json!(["SPAM"]));
    assert_eq!(junk["removeLabelIds"], serde_json::json!(["INBOX"]));

    let g = gmail(modifying());
    g.apply(&[mutation("m1", Operation::ReportNotJunk)])
        .unwrap();
    let not_junk = sent_body(&g, &single("m1"));
    assert_eq!(not_junk["addLabelIds"], serde_json::json!(["INBOX"]));
    assert_eq!(not_junk["removeLabelIds"], serde_json::json!(["SPAM"]));
}

#[test]
fn the_read_axis_is_the_presence_of_a_label_so_marking_read_removes_one() {
    let g = gmail(modifying());
    g.apply(&[mutation("m1", Operation::SetRead(true))])
        .unwrap();
    assert_eq!(
        sent_body(&g, &single("m1"))["removeLabelIds"],
        serde_json::json!(["UNREAD"])
    );
}

#[test]
fn deleting_to_trash_is_its_own_request_rather_than_a_label_change() {
    let mut r = account();
    r.respond(
        "POST",
        &wire::trash_target(&RemoteMessageId("m1".into())),
        Response {
            status: 200,
            headers: vec![],
            body: b"{\"id\":\"m1\"}".to_vec(),
        },
    );
    let g = gmail(r);
    g.apply(&[mutation("m1", Operation::DeleteToTrash)])
        .unwrap();
    assert_eq!(
        replay_of(&g).count_of("POST", &wire::trash_target(&RemoteMessageId("m1".into()))),
        1
    );
}

#[test]
fn permanent_delete_is_refused_and_no_request_leaves_at_all() {
    // The scope that permits it also authorizes sending. Reaching here means a caller
    // ignored the capability table, and the answer is a refusal rather than a substitute.
    let g = gmail(account());
    let outcome = g
        .apply(&[mutation("m1", Operation::PermanentlyDelete)])
        .unwrap();
    assert_eq!(
        outcome,
        vec![sift_provider::adapter::MutationOutcome::Refused]
    );
    assert!(
        replay_of(&g).performed.is_empty(),
        "a request went out for an operation this provider will not do"
    );
}

#[test]
fn adding_a_tag_that_does_not_exist_yet_creates_it_once() {
    let mut r = modifying();
    r.respond(
        "POST",
        &format!("{}/labels", wire::USER),
        Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":"Label_42","name":"Invoices","type":"user"}"#.to_vec(),
        },
    );
    let g = gmail(r);
    g.apply(&[
        mutation("m1", Operation::AddTag("Invoices".into())),
        mutation("m2", Operation::AddTag("Invoices".into())),
    ])
    .unwrap();
    assert_eq!(
        replay_of(&g).count_of("POST", &format!("{}/labels", wire::USER)),
        1,
        "the label was created twice"
    );
    assert_eq!(
        sent_body(&g, &wire::batch_modify_target())["addLabelIds"],
        serde_json::json!(["Label_42"])
    );
}

#[test]
fn removing_a_tag_the_message_never_had_succeeds_without_asking_the_server() {
    // Exactly-once *observable*: the state the intent wanted is the state that holds.
    let g = gmail(account());
    let outcome = g
        .apply(&[mutation("m1", Operation::RemoveTag("Nonexistent".into()))])
        .unwrap();
    assert_eq!(
        outcome,
        vec![sift_provider::adapter::MutationOutcome::Applied]
    );
    let posts: Vec<String> = wire_log(&g)
        .into_iter()
        .filter(|c| c.starts_with("POST "))
        .collect();
    assert!(posts.is_empty(), "a label change went out: {posts:?}");
}

/// #404: once the labels are held, that success is no evidence that the server is there. A
/// batch that carries anything besides is.
#[test]
fn what_is_settled_without_a_request_is_not_counted_as_answered() {
    let g = gmail(modifying());
    let absent = || mutation("m1", Operation::RemoveTag("Nonexistent".into()));
    g.apply(&[absent()]).unwrap();
    let read = g.answers();
    assert_eq!(read, wire_log(&g).len() as u64);
    assert!(read > 0);

    g.apply(&[absent(), mutation("m2", Operation::PermanentlyDelete)])
        .unwrap();
    // A term this provider cannot evaluate is refused before anything is asked.
    let elsewhere = [SearchTerm::Location("nowhere".into())];
    let _ = g.search(&elsewhere, 50);
    assert_eq!(g.answers(), wire_log(&g).len() as u64);
    assert_eq!(g.answers(), read);

    g.apply(&[absent(), mutation("m2", Operation::Archive)])
        .unwrap();
    assert_eq!(g.answers(), read + 1);
}

#[test]
fn a_mutation_against_a_message_that_is_gone_is_settled_rather_than_retried_forever() {
    let mut r = account();
    r.respond(
        "POST",
        &single("m1"),
        Response {
            status: 404,
            headers: vec![],
            body: b"{}".to_vec(),
        },
    );
    let g = gmail(r);
    assert_eq!(
        g.apply(&[mutation("m1", Operation::Archive)]).unwrap(),
        vec![sift_provider::adapter::MutationOutcome::Refused]
    );
}

// ---------------------------------------------------------------------------
// 6a. A batch, coalesced (#317): one label-change call per distinct change.
// ---------------------------------------------------------------------------

fn status(code: u16, body: &[u8]) -> Response {
    Response {
        status: code,
        headers: vec![],
        body: body.to_vec(),
    }
}

/// Every label-change body the adapter sent, in order.
fn modify_bodies(g: &Gmail<Replay>) -> Vec<serde_json::Value> {
    let replay = replay_of(g);
    replay
        .performed
        .iter()
        .zip(&replay.bodies)
        .filter(|(e, _)| e.target == wire::batch_modify_target())
        .map(|(_, b)| serde_json::from_slice(b).expect("the body was not JSON"))
        .collect()
}

/// Every single-message label change the adapter sent, in order, as the message the path
/// names and the body.
fn single_bodies(g: &Gmail<Replay>) -> Vec<(String, serde_json::Value)> {
    let replay = replay_of(g);
    let prefix = format!("{}/messages/", wire::USER);
    replay
        .performed
        .iter()
        .zip(&replay.bodies)
        .filter_map(|(e, b)| {
            let id = e.target.strip_prefix(&prefix)?.strip_suffix("/modify")?;
            Some((
                id.to_owned(),
                serde_json::from_slice(b).expect("the body was not JSON"),
            ))
        })
        .collect()
}

#[test]
fn fifty_archives_in_one_batch_are_one_call_naming_all_fifty() {
    let g = gmail(modifying());
    let batch: Vec<WireMutation> = (0..50)
        .map(|n| mutation(&format!("m{n}"), Operation::Archive))
        .collect();
    let outcomes = g.apply(&batch).unwrap();
    assert_eq!(
        outcomes,
        vec![sift_provider::adapter::MutationOutcome::Applied; 50]
    );
    let bodies = modify_bodies(&g);
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let ids: Vec<String> = (0..50).map(|n| format!("m{n}")).collect();
    assert_eq!(bodies[0]["ids"], serde_json::json!(ids));
    assert_eq!(bodies[0]["removeLabelIds"], serde_json::json!(["INBOX"]));
}

#[test]
fn a_mixed_batch_is_one_call_per_distinct_label_change_and_trash_stays_per_message() {
    let mut r = modifying();
    for id in ["m6", "m7"] {
        r.respond(
            "POST",
            &wire::trash_target(&RemoteMessageId(id.into())),
            status(200, format!("{{\"id\":\"{id}\"}}").as_bytes()),
        );
    }
    let g = gmail(r);
    let batch = [
        mutation("m0", Operation::Archive),
        mutation("m1", Operation::SetRead(true)),
        mutation("m2", Operation::Archive),
        mutation("m3", Operation::SetFlagged(true)),
        mutation("m4", Operation::SetRead(true)),
        mutation("m5", Operation::Archive),
        mutation("m6", Operation::DeleteToTrash),
        mutation("m7", Operation::DeleteToTrash),
    ];
    let outcomes = g.apply(&batch).unwrap();
    assert_eq!(
        outcomes,
        vec![sift_provider::adapter::MutationOutcome::Applied; 8]
    );
    let calls: Vec<(serde_json::Value, serde_json::Value, serde_json::Value)> = modify_bodies(&g)
        .into_iter()
        .map(|b| {
            (
                b["ids"].clone(),
                b["addLabelIds"].clone(),
                b["removeLabelIds"].clone(),
            )
        })
        .collect();
    use serde_json::json;
    assert_eq!(
        calls,
        [
            (json!(["m0", "m2", "m5"]), json!([]), json!(["INBOX"])),
            (json!(["m1", "m4"]), json!([]), json!(["UNREAD"])),
        ]
    );
    // The change only one message makes is the single-message call (#346).
    assert_eq!(
        single_bodies(&g),
        [(
            "m3".to_owned(),
            json!({"addLabelIds": ["STARRED"], "removeLabelIds": []})
        )]
    );
    for id in ["m6", "m7"] {
        assert_eq!(
            replay_of(&g).count_of("POST", &wire::trash_target(&RemoteMessageId(id.into()))),
            1
        );
    }
}

#[test]
fn a_refused_call_is_asked_again_per_message_so_only_the_gone_one_is_refused() {
    // D-85's per-intent outcome: the provider refuses a call naming three when one of them is
    // gone, and the other two must not settle as refused with it.
    let mut r = account();
    r.respond("POST", &wire::batch_modify_target(), status(404, b""));
    for (id, code) in [("m1", 204), ("m2", 404), ("m3", 204)] {
        r.respond("POST", &single(id), status(code, b""));
    }
    let g = gmail(r);
    let outcomes = g
        .apply(&[
            mutation("m1", Operation::Archive),
            mutation("m2", Operation::Archive),
            mutation("m3", Operation::Archive),
        ])
        .unwrap();
    use sift_provider::adapter::MutationOutcome::{Applied, Refused};
    assert_eq!(outcomes, vec![Applied, Refused, Applied]);
    let ids: Vec<serde_json::Value> = modify_bodies(&g)
        .into_iter()
        .map(|b| b["ids"].clone())
        .collect();
    assert_eq!(ids, [serde_json::json!(["m1", "m2", "m3"])]);
    // #346: each call of the fan-out is the single-message call, at a tenth of the units.
    let fanned: Vec<String> = single_bodies(&g).into_iter().map(|(id, _)| id).collect();
    assert_eq!(fanned, ["m1", "m2", "m3"]);
}

#[test]
fn a_rate_limit_stated_as_a_refusal_fails_the_batch_rather_than_fanning_out() {
    // Asking again message by message would answer a rate limit with more requests.
    let mut r = account();
    r.respond(
        "POST",
        &wire::batch_modify_target(),
        status(
            403,
            br#"{"error":{"code":403,"message":"slow down","errors":[{"reason":"rateLimitExceeded"}]}}"#,
        ),
    );
    let g = gmail(r);
    let error = g
        .apply(&[
            mutation("m1", Operation::Archive),
            mutation("m2", Operation::Archive),
        ])
        .unwrap_err();
    assert_eq!(
        g.classify(&error),
        sift_provider::adapter::Failure::Transient
    );
    assert_eq!(
        replay_of(&g).count_of("POST", &wire::batch_modify_target()),
        1
    );
}

// ---------------------------------------------------------------------------
// 7. Every intent, pinned to the request it makes.
//
// The individual tests above check one behaviour each. This section is a different
// question, and the one that matters before a real mailbox is connected: **given FR-13's
// closed set, what does each member actually put on the wire, and is there anything on the
// wire that no member should have put there?**
//
// A per-intent test cannot answer the second half. A table can.
// ---------------------------------------------------------------------------

/// The whole of FR-13, with the exact call each one makes.
///
/// Read this as the answer to "what will Sift do to my mailbox". Two entries are worth
/// pausing on: permanent delete makes **no request at all**, and nothing anywhere reaches
/// `messages.delete`.
#[test]
fn every_intent_makes_exactly_the_request_it_should_and_no_other() {
    let expected: &[(&str, Operation, &[&str])] = &[
        (
            "archive",
            Operation::Archive,
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "delete-to-trash",
            Operation::DeleteToTrash,
            &["POST /gmail/v1/users/me/messages/m1/trash"],
        ),
        // **Nothing.** The scope Sift asks for cannot permanently delete, and the scope that
        // can also authorizes sending — which the no-send constraint forbids outright. So this
        // is refused inside the adapter and never becomes a request.
        ("permanently-delete", Operation::PermanentlyDelete, &[]),
        (
            "move-to",
            Operation::MoveTo(RemoteFolderId("Label_11".into())),
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "mark-read",
            Operation::SetRead(true),
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "mark-unread",
            Operation::SetRead(false),
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "flag",
            Operation::SetFlagged(true),
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "unflag",
            Operation::SetFlagged(false),
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "add-tag",
            Operation::AddTag("Receipts".into()),
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "remove-tag",
            Operation::RemoveTag("Receipts".into()),
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "report-junk",
            Operation::ReportJunk,
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
        (
            "report-not-junk",
            Operation::ReportNotJunk,
            &["POST /gmail/v1/users/me/messages/m1/modify"],
        ),
    ];

    for (name, operation, calls) in expected {
        let mut r = modifying();
        r.respond(
            "POST",
            &wire::trash_target(&RemoteMessageId("m1".into())),
            Response {
                status: 200,
                headers: vec![],
                body: br#"{"id":"m1"}"#.to_vec(),
            },
        );
        let g = gmail(r);
        // The labels fetch is the adapter resolving a name to an identifier, and it happens
        // once. Filtering it out leaves exactly the mutation traffic.
        let _ = g.apply(&[mutation("m1", operation.clone())]);
        let log: Vec<String> = wire_log(&g)
            .into_iter()
            .filter(|c| !c.contains("/labels") && !c.contains("/profile"))
            .collect();
        assert_eq!(
            log,
            calls.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>(),
            "`{name}` did not make the calls it should"
        );
    }
}

/// The one that would be unrecoverable. `messages.delete` bypasses the Trash entirely, and
/// nothing in FR-13's set may reach it — not by any operation, and not by any sequence.
#[test]
fn nothing_in_the_intent_set_can_reach_the_endpoint_that_deletes_without_a_trash() {
    let every = [
        Operation::Archive,
        Operation::DeleteToTrash,
        Operation::PermanentlyDelete,
        Operation::MoveTo(RemoteFolderId("Label_11".into())),
        Operation::SetRead(true),
        Operation::SetRead(false),
        Operation::SetFlagged(true),
        Operation::SetFlagged(false),
        Operation::AddTag("Receipts".into()),
        Operation::RemoveTag("Receipts".into()),
        Operation::ReportJunk,
        Operation::ReportNotJunk,
    ];
    let mut r = modifying();
    r.respond(
        "POST",
        &wire::trash_target(&RemoteMessageId("m1".into())),
        Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":"m1"}"#.to_vec(),
        },
    );
    let g = gmail(r);
    let batch: Vec<WireMutation> = every.iter().cloned().map(|o| mutation("m1", o)).collect();
    let _ = g.apply(&batch);

    for call in wire_log(&g) {
        assert!(
            !call.starts_with("DELETE "),
            "a DELETE reached the wire: {call}"
        );
        // Gmail's own permanent deletion is `DELETE …/messages/{id}` and the batch form is
        // `POST …/messages/batchDelete`. Neither may appear.
        assert!(
            !call.contains("batchDelete"),
            "the batch delete endpoint was called: {call}"
        );
    }
}

/// Permanent deletion is refused **inside the adapter**, so it cannot be reached by anything
/// above it that ignored the capability table. The refusal is settled rather than retryable:
/// a retry of something the provider will never do is a loop.
#[test]
fn permanent_deletion_is_refused_without_a_request_and_is_not_retryable() {
    let g = gmail(modifying());
    let outcomes = g
        .apply(&[mutation("m1", Operation::PermanentlyDelete)])
        .expect("the batch itself succeeds");

    assert_eq!(
        outcomes,
        vec![sift_provider::adapter::MutationOutcome::Refused]
    );
    let mutations: Vec<String> = wire_log(&g)
        .into_iter()
        .filter(|c| !c.contains("/labels") && !c.contains("/profile"))
        .collect();
    assert!(
        mutations.is_empty(),
        "permanent deletion put something on the wire: {mutations:?}"
    );
}

/// The capability table is what the layers above plan against, so it has to agree with what
/// the adapter will actually do. Two answers to "can this account permanently delete" is how
/// an action gets offered that then refuses.
#[test]
fn the_declared_capability_and_the_adapter_agree_about_permanent_deletion() {
    let g = gmail(modifying());
    assert!(
        !g.capabilities().permanent_delete,
        "the capability says it can, and the adapter refuses"
    );
}

/// Trashing is recoverable, and that is the whole reason `delete` means this. A message in
/// the provider's own Trash is one the user can get back through any client they own.
#[test]
fn delete_means_the_providers_own_trash_and_the_message_is_still_there() {
    let mut r = modifying();
    r.respond(
        "POST",
        &wire::trash_target(&RemoteMessageId("m1".into())),
        Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":"m1","labelIds":["TRASH"]}"#.to_vec(),
        },
    );
    let g = gmail(r);
    let outcomes = g
        .apply(&[mutation("m1", Operation::DeleteToTrash)])
        .unwrap();
    assert_eq!(
        outcomes,
        vec![sift_provider::adapter::MutationOutcome::Applied]
    );
    assert_eq!(
        replay_of(&g).count_of("POST", &wire::trash_target(&RemoteMessageId("m1".into()))),
        1
    );
    // And the untrash endpoint exists, which is what makes the compensation reachable.
    assert!(wire::untrash_target(&RemoteMessageId("m1".into())).ends_with("/untrash"));
}
