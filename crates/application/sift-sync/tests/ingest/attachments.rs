//! FR-20's `has:attachment`, recorded at ingest where the envelope says it (#288).

use super::*;

fn presence(account: &Account, remote: &str) -> bool {
    account
        .store
        .query_row(
            "SELECT has_attachments FROM message WHERE remote_id = ?1",
            [remote],
            |r| r.get::<_, i64>(0),
        )
        .expect("held")
        != 0
}

fn with(attachments: Option<bool>, id: &str) -> Envelope {
    Envelope {
        attachments,
        ..envelope(id, "Hello", 100)
    }
}

#[test]
fn an_envelope_that_says_records_presence_and_one_that_does_not_keeps_it() {
    let s = Scratch::new("attachments");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let apply = |account: &mut Account, envelopes: &[Envelope], cursor: &str| {
        let changes = envelopes
            .iter()
            .map(|e| present(&e.id.0, Provenance::Delivered))
            .collect();
        ingest::apply_page(
            &mut account.store,
            folder,
            &page(changes, cursor, false).unwrap(),
            envelopes,
            &ids(),
        )
        .unwrap();
    };

    // Inserted: what the envelope said, and nothing where it said nothing.
    apply(
        &mut account,
        &[
            with(Some(true), "m1"),
            with(Some(false), "m2"),
            with(None, "m3"),
        ],
        "c1",
    );
    assert!(presence(&account, "m1"));
    assert!(!presence(&account, "m2"));
    assert!(!presence(&account, "m3"));

    // An open recorded m3's attachment; a refetch that does not say leaves it, and one that
    // says replaces it.
    account
        .store
        .execute(
            "UPDATE message SET has_attachments = 1 WHERE remote_id = 'm3'",
            [],
        )
        .unwrap();
    apply(
        &mut account,
        &[with(None, "m3"), with(Some(false), "m1")],
        "c2",
    );
    assert!(presence(&account, "m3"));
    assert!(!presence(&account, "m1"));

    // A search hit is ingested by the same rule.
    ingest::ingest_found(&mut account.store, &[with(Some(true), "m4")], &ids()).unwrap();
    assert!(presence(&account, "m4"));
}

#[test]
fn presence_owed_to_held_mail_is_paid_a_page_at_a_time_and_then_cleared() {
    let s = Scratch::new("attachments-owed");
    let mut account = s.open();

    // An empty store owes nothing: whatever it ingests from now on is recorded as it arrives.
    assert!(!ingest::owe_attachment_presence(&account.store).unwrap());
    assert_eq!(
        ingest::attachment_presence_page(&account.store, 2).unwrap(),
        None
    );

    // Three messages held at the default, one of them a held departure with no identifier.
    ingest::ingest_found(
        &mut account.store,
        &[with(None, "m1"), with(None, "m2"), with(None, "m3")],
        &ids(),
    )
    .unwrap();
    account
        .store
        .execute(
            "UPDATE message SET remote_id = NULL WHERE remote_id = 'm2'",
            [],
        )
        .unwrap();
    assert!(ingest::owe_attachment_presence(&account.store).unwrap());

    // The first page covers two rows and asks only for the one with an identifier to ask by.
    let first = ingest::attachment_presence_page(&account.store, 2)
        .unwrap()
        .expect("owed");
    assert!(!first.last);
    assert_eq!(first.ask.len(), 1);
    let asked = first.ask[0].0.clone();
    ingest::settle_attachment_presence(&mut account.store, &first, &[with(Some(true), &asked)])
        .unwrap();
    assert!(presence(&account, &asked));
    assert!(ingest::attachment_presence_owed(&account.store).unwrap());
    // Owing again keeps the place rather than starting over.
    assert!(ingest::owe_attachment_presence(&account.store).unwrap());

    // The second picks up after it, and settling the last page clears the debt — including
    // for a message the provider did not answer for, which keeps the default.
    let second = ingest::attachment_presence_page(&account.store, 2)
        .unwrap()
        .expect("owed");
    assert!(second.last);
    assert_eq!(second.ask.len(), 1);
    assert_ne!(second.ask[0].0, asked);
    ingest::settle_attachment_presence(&mut account.store, &second, &[]).unwrap();
    assert!(!presence(&account, &second.ask[0].0));
    assert!(!ingest::attachment_presence_owed(&account.store).unwrap());
    assert_eq!(
        ingest::attachment_presence_page(&account.store, 2).unwrap(),
        None
    );
}
