//! Removal — a message in two places does not vanish from one.

use super::*;

#[test]
fn leaving_one_folder_of_two_is_an_archive_rather_than_a_disappearance() {
    let s = Scratch::new("two-places");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    let in_id = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let arch = ingest::folder_local_id(&account.store, &RemoteFolderId("ARCH".into())).unwrap();
    let ids = ids();

    for folder in [in_id, arch] {
        ingest::apply_page(
            &mut account.store,
            folder,
            &page(vec![present("m1", Provenance::Discovered)], "c1", false).unwrap(),
            &[envelope("m1", "one", 100)],
            &ids,
        )
        .unwrap();
    }

    ingest::apply_page(
        &mut account.store,
        in_id,
        &page(
            vec![Change::Removed {
                id: RemoteMessageId("m1".into()),
            }],
            "c2",
            false,
        )
        .unwrap(),
        &[],
        &ids,
    )
    .unwrap();

    let held: i64 = account
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 1, "a message still in another folder was deleted");
    let locations: i64 = account
        .store
        .query_row("SELECT count(*) FROM message_location", [], |r| r.get(0))
        .unwrap();
    assert_eq!(locations, 1);
}

#[test]
fn leaving_the_last_folder_removes_the_message() {
    let s = Scratch::new("last-place");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![present("m1", Provenance::Discovered)], "c1", false).unwrap(),
        &[envelope("m1", "one", 100)],
        &ids,
    )
    .unwrap();
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(
            vec![Change::Removed {
                id: RemoteMessageId("m1".into()),
            }],
            "c2",
            false,
        )
        .unwrap(),
        &[],
        &ids,
    )
    .unwrap();
    let held: i64 = account
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 0);
}

#[test]
fn removing_a_message_this_account_never_held_is_not_an_error() {
    // Ordinary during a recovery, and during a re-walk that overlaps a delta.
    let s = Scratch::new("remove-unknown");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let report = ingest::apply_page(
        &mut account.store,
        folder,
        &page(
            vec![Change::Removed {
                id: RemoteMessageId("never-seen".into()),
            }],
            "c1",
            false,
        )
        .unwrap(),
        &[],
        &ids(),
    )
    .unwrap();
    assert_eq!(report.removed, 0);
}
