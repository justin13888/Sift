//! FR-20's recipient text: To and Cc together, so `to:` finds mail one was copied on (#289).

use super::*;

fn recipients(account: &Account, remote: &str) -> String {
    account
        .store
        .query_row(
            "SELECT recipients FROM message WHERE remote_id = ?1",
            [remote],
            |r| r.get(0),
        )
        .expect("held")
}

fn copied(id: &str, cc: &[&str]) -> Envelope {
    Envelope {
        cc: cc.iter().map(|&a| a.to_owned()).collect(),
        ..envelope(id, "Hello", 100)
    }
}

#[test]
fn cc_is_recipient_text_when_inserted_refreshed_and_found() {
    let s = Scratch::new("recipients");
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

    // Inserted: To, then Cc.
    apply(
        &mut account,
        &[copied("m1", &["alice@example.test"]), copied("m2", &[])],
        "c1",
    );
    assert_eq!(
        recipients(&account, "m1"),
        "me@example.test, alice@example.test"
    );
    assert_eq!(recipients(&account, "m2"), "me@example.test");

    // A row ingested before Cc was read gains it on its next envelope refresh; nothing else
    // re-derives it.
    apply(&mut account, &[copied("m2", &["bob@example.test"])], "c2");
    assert_eq!(
        recipients(&account, "m2"),
        "me@example.test, bob@example.test"
    );

    // A search hit is ingested by the same rule.
    ingest::ingest_found(
        &mut account.store,
        &[copied("m3", &["carol@example.test"])],
        &ids(),
    )
    .unwrap();
    assert_eq!(
        recipients(&account, "m3"),
        "me@example.test, carol@example.test"
    );
}
