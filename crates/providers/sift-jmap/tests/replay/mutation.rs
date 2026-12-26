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

/// The recorded mailbox list with the `archive` and `junk` roles taken off.
fn mailboxes_without_roles() -> Value {
    mailboxes_without(&["archive", "junk"])
}

/// The recorded mailbox list with each of `roles` taken off the mailbox that carried it.
fn mailboxes_without(roles: &[&str]) -> Value {
    let mut response = serde_json::from_slice::<Value>(MAILBOXES).unwrap()["response"].take();
    for mailbox in response["methodResponses"][0][1]["list"]
        .as_array_mut()
        .unwrap()
    {
        if mailbox["role"].as_str().is_some_and(|r| roles.contains(&r)) {
            mailbox["role"] = Value::Null;
        }
    }
    response
}

/// Every operation in one batch, one message each, and the exact patch each must become.
///
/// The set is answered only to the request built from these patches, so a patch that differs
/// in any property fails with `NoFixture` rather than being answered.
fn every_intent(with_roles: bool) -> (Vec<WireMutation>, serde_json::Map<String, Value>) {
    let tag = || "receipts".to_owned();
    let mut cases = vec![
        (
            "r1",
            Operation::SetRead(true),
            json!({ "keywords/$seen": true }),
        ),
        (
            "r0",
            Operation::SetRead(false),
            json!({ "keywords/$seen": null }),
        ),
        (
            "f1",
            Operation::SetFlagged(true),
            json!({ "keywords/$flagged": true }),
        ),
        (
            "f0",
            Operation::SetFlagged(false),
            json!({ "keywords/$flagged": null }),
        ),
        (
            "t1",
            Operation::AddTag(tag()),
            json!({ "keywords/receipts": true }),
        ),
        (
            "t0",
            Operation::RemoveTag(tag()),
            json!({ "keywords/receipts": null }),
        ),
        (
            "mv",
            Operation::MoveTo(RemoteFolderId("i".into())),
            json!({ "mailboxIds": { "i": true } }),
        ),
        (
            "nj",
            Operation::ReportNotJunk,
            json!({ "keywords/$junk": null, "keywords/$notjunk": true, "mailboxIds": { "a": true } }),
        ),
        (
            "tr",
            Operation::DeleteToTrash,
            json!({ "mailboxIds": { "b": true } }),
        ),
    ];
    if with_roles {
        cases.extend([
            (
                "ar",
                Operation::Archive,
                json!({ "mailboxIds/a": null, "mailboxIds/h": true }),
            ),
            (
                "jk",
                Operation::ReportJunk,
                json!({ "keywords/$junk": true, "keywords/$notjunk": null, "mailboxIds": { "c": true } }),
            ),
        ]);
    }
    let mut update = serde_json::Map::new();
    let mut batch = Vec::new();
    for (id, operation, patch) in cases {
        update.insert(id.to_owned(), patch);
        batch.push(mutation(id, operation));
    }
    // With no archive mailbox there is nowhere to land the message, and leaving it in no
    // mailbox is a patch the protocol forbids, so archive puts nothing in the set (#310). With
    // no junk mailbox a report would leave the message in the inbox it was reported from, so
    // it puts nothing in the set either (#313).
    if !with_roles {
        batch.push(mutation("ar", Operation::Archive));
        batch.push(mutation("jk", Operation::ReportJunk));
    }
    // A permanent deletion is a destruction in the same set, never a patch.
    batch.push(mutation("pd", Operation::PermanentlyDelete));
    (batch, update)
}

/// Apply [`every_intent`] over the recorded mailbox list, or the one without its archive and
/// junk roles, and return the outcomes and the methods each request carried.
fn apply_every_intent(with_roles: bool) -> (Vec<MutationOutcome>, Vec<Vec<String>>) {
    let (batch, update) = every_intent(with_roles);
    let mut r = discovered();
    let mailboxes = if with_roles {
        serde_json::from_slice::<Value>(MAILBOXES).unwrap()["response"].clone()
    } else {
        mailboxes_without_roles()
    };
    constructed(&mut r, &[wire::mailboxes_call(ACCOUNT)], mailboxes);
    let updated: serde_json::Map<String, Value> =
        update.keys().map(|id| (id.clone(), Value::Null)).collect();
    constructed(
        &mut r,
        &[wire::set_call(ACCOUNT, &update, &["pd"])],
        json!({ "methodResponses": [["Email/set", {
            "accountId": ACCOUNT, "updated": updated, "destroyed": ["pd"],
        }, "u"]] }),
    );
    let j = jmap(r);
    let outcomes = j.apply(&batch).unwrap();
    let posts = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .map(|(_, _, body)| methods(&body))
        .collect();
    (outcomes, posts)
}

#[test]
fn every_intent_makes_exactly_the_patch_it_should_and_no_other_method() {
    // FR-13's intent set, each pinned to its wire form (#298). The Gmail suite has the same
    // check; this is JMAP's.
    for with_roles in [true, false] {
        let (batch, _) = every_intent(with_roles);
        let (outcomes, posts) = apply_every_intent(with_roles);
        for (mutation, outcome) in batch.iter().zip(&outcomes) {
            // Archive with no archive mailbox (#310), and a junk report with no junk mailbox
            // (#313), are refused without a request.
            let refused = matches!(
                mutation.operation,
                Operation::Archive | Operation::ReportJunk
            );
            let expected = if !with_roles && refused {
                MutationOutcome::Refused
            } else {
                MutationOutcome::Applied
            };
            assert_eq!(*outcome, expected, "roles: {with_roles}: {mutation:?}");
        }
        assert_eq!(
            posts,
            [vec!["Mailbox/get".to_owned()], vec!["Email/set".to_owned()]],
            "roles: {with_roles}"
        );
    }
}

#[test]
fn archive_with_no_archive_mailbox_is_refused_without_emptying_a_membership() {
    // #310: removing the inbox from a message in no other mailbox leaves it in none, which
    // RFC 8621 forbids. With nowhere to land it, nothing is sent.
    let mut r = discovered();
    constructed(
        &mut r,
        &[wire::mailboxes_call(ACCOUNT)],
        mailboxes_without_roles(),
    );
    let j = jmap(r);
    let outcomes = j.apply(&[mutation("eaaaaab", Operation::Archive)]).unwrap();
    assert_eq!(outcomes, [MutationOutcome::Refused]);
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .map(|(_, _, body)| methods(&body))
        .collect();
    assert_eq!(posts, [vec!["Mailbox/get".to_owned()]]);
}

#[test]
fn an_account_with_no_archive_mailbox_declares_no_archive_once_it_has_read_the_list() {
    // #330 and D-98: the mailbox list refines the declared table, so the intent the patch
    // would refuse is absent rather than offered — and only on the account that lacks one.
    for (mailboxes, archive) in [
        (
            serde_json::from_slice::<Value>(MAILBOXES).unwrap()["response"].clone(),
            ArchiveSemantics::RemoveFromInbox,
        ),
        (mailboxes_without_roles(), ArchiveSemantics::None),
    ] {
        let mut r = discovered();
        constructed(&mut r, &[wire::mailboxes_call(ACCOUNT)], mailboxes);
        let j = jmap(r);
        assert!(j.capabilities().offers_archive(), "before the list");
        // #354: the archive row is still the declared one until the list has been read, even
        // once the session has refined the batch rows.
        assert!(!j.capabilities_refined(), "before the session");
        j.session().unwrap();
        assert!(!j.capabilities_refined(), "before the list");
        j.enumerate_folders().unwrap();
        assert!(j.capabilities_refined(), "after the list");
        assert_eq!(j.capabilities().archive, archive);
        // The session's own refinement survives the mailbox list's.
        assert_ne!(j.capabilities().max_mutation_batch_size, Magnitude::Unknown);
    }
}

#[test]
fn an_account_with_no_junk_mailbox_declares_no_junk_reporting_once_it_has_read_the_list() {
    // #332, FR-39 and D-98: as archive is, junk reporting is refined from the mailbox list, so
    // the report the patch would refuse is absent rather than offered — and each role's
    // absence takes away only its own intent.
    for (lacking, archive, junk) in [
        (
            &[][..],
            ArchiveSemantics::RemoveFromInbox,
            JunkReporting::NativeReport,
        ),
        (
            &["junk"][..],
            ArchiveSemantics::RemoveFromInbox,
            JunkReporting::None,
        ),
        (
            &["archive"][..],
            ArchiveSemantics::None,
            JunkReporting::NativeReport,
        ),
        (
            &["archive", "junk"][..],
            ArchiveSemantics::None,
            JunkReporting::None,
        ),
    ] {
        let mut r = discovered();
        constructed(
            &mut r,
            &[wire::mailboxes_call(ACCOUNT)],
            mailboxes_without(lacking),
        );
        let j = jmap(r);
        assert!(j.capabilities().offers_junk_report(), "before the list");
        j.enumerate_folders().unwrap();
        assert_eq!(j.capabilities().archive, archive, "{lacking:?}");
        assert_eq!(j.capabilities().junk_reporting, junk, "{lacking:?}");
        assert_ne!(j.capabilities().max_mutation_batch_size, Magnitude::Unknown);
    }
}

#[test]
fn a_junk_report_with_no_junk_mailbox_is_refused_without_a_request() {
    // #313: the keywords alone would leave the message in the inbox it was reported from, and
    // the row would come back once the report settled. With nowhere to move it, nothing is
    // sent.
    let mut r = discovered();
    constructed(
        &mut r,
        &[wire::mailboxes_call(ACCOUNT)],
        mailboxes_without(&["junk"]),
    );
    let j = jmap(r);
    let outcomes = j
        .apply(&[mutation("eaaaaab", Operation::ReportJunk)])
        .unwrap();
    assert_eq!(outcomes, [MutationOutcome::Refused]);
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .map(|(_, _, body)| methods(&body))
        .collect();
    assert_eq!(posts, [vec!["Mailbox/get".to_owned()]]);
}

#[test]
fn delete_to_trash_with_no_trash_mailbox_is_refused_without_a_request() {
    // #311: trash replaces the whole membership, so with no trash role there is nowhere to put
    // the message and nothing is sent — not an empty membership, and not a destruction.
    let mut r = discovered();
    constructed(
        &mut r,
        &[wire::mailboxes_call(ACCOUNT)],
        mailboxes_without(&["trash"]),
    );
    let j = jmap(r);
    let outcomes = j
        .apply(&[mutation("eaaaaab", Operation::DeleteToTrash)])
        .unwrap();
    assert_eq!(outcomes, [MutationOutcome::Refused]);
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .map(|(_, _, body)| methods(&body))
        .collect();
    assert_eq!(posts, [vec!["Mailbox/get".to_owned()]]);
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

/// #404: a batch and a search the adapter settles from the session and the mailbox list it
/// already holds are no evidence that the server is there. One that carries anything is.
#[test]
fn what_is_settled_without_a_request_is_not_counted_as_answered() {
    let j = jmap(account(&[SET]));
    let untaggable = || mutation("m1", Operation::AddTag("two words".into()));
    let nowhere = [SearchTerm::Location("nowhere".into())];
    // The first has to read the session and the mailboxes, and the server answers those.
    j.apply(&[untaggable()]).unwrap();
    let read = j.answers();
    assert_eq!(read, asked(&j).len() as u64);
    assert!(read > 0);

    assert_eq!(
        j.apply(&[untaggable()]).unwrap(),
        [MutationOutcome::Refused]
    );
    assert!(j.search(&nowhere, 50).unwrap().is_empty());
    assert_eq!(j.answers(), read);

    // The recorded set, with one intent among it that is settled here.
    let outcomes = j
        .apply(&[
            untaggable(),
            mutation("eaaaaab", Operation::Archive),
            mutation("uaaaaaf", Operation::SetRead(true)),
            mutation("maaaaad", Operation::AddTag("receipts".into())),
            mutation("qaaaaae", Operation::DeleteToTrash),
            mutation("zzzzzzz", Operation::SetFlagged(true)),
        ])
        .unwrap();
    assert_eq!(
        outcomes[..2],
        [MutationOutcome::Refused, MutationOutcome::Applied]
    );
    assert_eq!(j.answers(), read + 1);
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
