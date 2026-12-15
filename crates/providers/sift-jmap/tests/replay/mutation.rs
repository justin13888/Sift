//! Mutations.

use super::*;

// ---------------------------------------------------------------------------
// 6. Mutations.
// ---------------------------------------------------------------------------

#[test]
fn a_batch_is_one_set_and_each_intent_is_the_patch_it_should_be() {
    let j = jmap(account(&[SET]));
    let outcomes = j
        .apply(&[
            mutation("eaaaaab", Operation::Archive),
            mutation("uaaaaaf", Operation::SetRead(true)),
            mutation("maaaaad", Operation::AddTag("receipts".into())),
            mutation("qaaaaae", Operation::DeleteToTrash),
            mutation("zzzzzzz", Operation::SetFlagged(true)),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [
            MutationOutcome::Applied,
            MutationOutcome::Applied,
            MutationOutcome::Applied,
            MutationOutcome::Applied,
            // The message is gone; the intent cannot apply and never will.
            MutationOutcome::Refused,
        ]
    );
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .collect();
    // The mailbox list (for the roles) and the one set.
    assert_eq!(posts.len(), 2);
    let update = &posts[1].2["methodCalls"][0][1]["update"];
    // Archive leaves the inbox and lands in the archive mailbox, by role.
    assert_eq!(
        update["eaaaaab"],
        json!({ "mailboxIds/a": null, "mailboxIds/h": true })
    );
    // Trash replaces the membership with the trash mailbox, by role.
    assert_eq!(update["qaaaaae"], json!({ "mailboxIds": { "b": true } }));
    assert!(posts[1].2["methodCalls"][0][1].get("ifInState").is_none());
}

#[test]
fn permanent_deletion_is_a_destruction_and_destroying_what_is_gone_has_succeeded() {
    let j = jmap(account(&[DESTROY]));
    let outcomes = j
        .apply(&[
            mutation("qaaaaae", Operation::PermanentlyDelete),
            mutation("zzzzzzz", Operation::PermanentlyDelete),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Applied, MutationOutcome::Applied]
    );
}

#[test]
fn a_tag_the_protocol_cannot_carry_is_refused_without_a_request() {
    let j = jmap(account(&[]));
    let outcomes = j
        .apply(&[
            mutation("m1", Operation::AddTag("two words".into())),
            mutation("m2", Operation::AddTag("$seen".into())),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Refused, MutationOutcome::Refused]
    );
    assert!(
        asked(&j)
            .iter()
            .all(|(_, _, body)| !methods(body).contains(&"Email/set".to_owned())),
        "a set was sent for intents that could not apply"
    );
}

#[test]
fn junk_reporting_sets_the_keywords_and_moves_by_role() {
    let mut update = serde_json::Map::new();
    update.insert(
        "m1".into(),
        json!({ "keywords/$junk": true, "keywords/$notjunk": null, "mailboxIds": { "c": true } }),
    );
    update.insert(
        "m2".into(),
        json!({ "keywords/$junk": null, "keywords/$notjunk": true, "mailboxIds": { "a": true } }),
    );
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::set_call(ACCOUNT, &update, &[])],
        json!({ "methodResponses": [["Email/set", {
            "accountId": ACCOUNT, "updated": { "m1": null, "m2": null },
        }, "u"]] }),
    );
    let j = jmap(r);
    let outcomes = j
        .apply(&[
            mutation("m1", Operation::ReportJunk),
            mutation("m2", Operation::ReportNotJunk),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Applied, MutationOutcome::Applied]
    );
}

#[test]
fn an_intent_the_server_answered_nothing_about_is_unknown_rather_than_guessed() {
    let mut update = serde_json::Map::new();
    update.insert("m1".into(), json!({ "keywords/$seen": true }));
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::set_call(ACCOUNT, &update, &[])],
        json!({ "methodResponses": [["Email/set", { "accountId": ACCOUNT }, "u"]] }),
    );
    let j = jmap(r);
    assert_eq!(
        j.apply(&[mutation("m1", Operation::SetRead(true))])
            .unwrap(),
        [MutationOutcome::Unknown]
    );
}

#[test]
fn a_set_the_server_failed_is_retryable_and_one_it_refused_is_settled() {
    for (kind, expected) in [
        ("serverFail", MutationOutcome::Transient),
        ("accountReadOnly", MutationOutcome::Refused),
    ] {
        let mut update = serde_json::Map::new();
        update.insert("m1".into(), json!({ "keywords/$flagged": true }));
        let mut r = account(&[]);
        constructed(
            &mut r,
            &[wire::set_call(ACCOUNT, &update, &[])],
            json!({ "methodResponses": [["error", { "type": kind }, "u"]] }),
        );
        let j = jmap(r);
        assert_eq!(
            j.apply(&[mutation("m1", Operation::SetFlagged(true))])
                .unwrap(),
            [expected],
            "{kind}"
        );
    }
}

#[test]
fn a_read_may_be_reissued_after_an_unknown_outcome_and_a_set_may_not() {
    // #284: a pooled connection the server closed lost a read every poll, and a read is the
    // one request that may simply be sent again. A set is reconciled instead (NFR-17).
    let id = RemoteMessageId("m1".into());
    let folder = RemoteFolderId("a".into());
    for reads in [
        vec![wire::mailboxes_call(ACCOUNT)],
        wire::changes_calls(ACCOUNT, "s1", 50),
        vec![wire::changes_call(ACCOUNT, "s1", 50)],
        vec![wire::page_call(ACCOUNT, &folder, None, 50)],
        vec![wire::envelopes_call(ACCOUNT, core::slice::from_ref(&id))],
        vec![wire::structure_call(ACCOUNT, &id)],
        vec![wire::source_call(ACCOUNT, &id)],
        vec![wire::search_call(ACCOUNT, json!({}), 50)],
    ] {
        assert!(wire::reads_only(&reads), "{reads:?}");
    }
    let set = wire::set_call(ACCOUNT, &serde_json::Map::new(), &["m1"]);
    assert!(!wire::reads_only(std::slice::from_ref(&set)));
    assert!(!wire::reads_only(&[wire::mailboxes_call(ACCOUNT), set]));
    assert!(!wire::reads_only(&[wire::call(
        "Email/import",
        json!({}),
        "i"
    )]));
    assert!(!wire::reads_only(&[json!("not a call")]));
}

#[test]
fn the_adapter_declares_its_reads_reissuable_and_its_set_not() {
    // #284, the wiring: the transport reissues what the request declares, so the declaration
    // is what has to be right. The mailbox list is a read; the set is not.
    // The recorded set answers only the batch it was recorded for.
    let j = jmap(account(&[SET]));
    j.apply(&[
        mutation("eaaaaab", Operation::Archive),
        mutation("uaaaaaf", Operation::SetRead(true)),
        mutation("maaaaad", Operation::AddTag("receipts".into())),
        mutation("qaaaaae", Operation::DeleteToTrash),
        mutation("zzzzzzz", Operation::SetFlagged(true)),
    ])
    .unwrap();
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .zip(&j.transport().0.reissuable)
        .filter(|((verb, _, _), _)| verb == "POST")
        .map(|((_, _, body), &reissuable)| (methods(&body), reissuable))
        .collect();
    assert_eq!(
        posts,
        [
            (vec!["Mailbox/get".to_owned()], true),
            (vec!["Email/set".to_owned()], false),
        ]
    );
}
