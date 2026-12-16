//! Folders — D-83.

use super::*;

#[test]
fn the_inbox_is_watched_on_discovery_and_the_others_are_not() {
    // FR-43: a discovered folder is discovered, not adopted. The inbox is the exception,
    // because an account whose inbox is not watched is an account that shows nothing.
    let s = Scratch::new("watched");
    let account = s.open();
    let report = ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    assert_eq!(report.discovered.len(), 2);
    let watched = ingest::watched_folders(&account.store).unwrap();
    assert_eq!(watched.len(), 1);
    assert_eq!(watched[0].1.0, "INBOX");
}

#[test]
fn a_folder_that_stops_appearing_is_retired_and_its_messages_stay_reachable() {
    // D-83. The difference between a folder disappearing from a sidebar and a user's mail
    // disappearing.
    let s = Scratch::new("retire");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    let arch = ingest::folder_local_id(&account.store, &RemoteFolderId("ARCH".into())).unwrap();
    ingest::set_watched(&account.store, arch, true).unwrap();

    let ids = ids();
    let delta = page(vec![present("m1", Provenance::Discovered)], "c1", false).unwrap();
    ingest::apply_page(
        &mut account.store,
        arch,
        &delta,
        &[envelope("m1", "kept", 100)],
        &ids,
    )
    .unwrap();

    let report = ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    assert_eq!(report.retired, vec!["ARCH".to_owned()]);

    let held: i64 = account
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 1, "retiring a folder deleted its messages");
}

#[test]
fn a_folder_that_comes_back_keeps_the_cursor_it_had() {
    // Deleting and recreating would restart a completed backfill.
    let s = Scratch::new("unretire");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    let arch = ingest::folder_local_id(&account.store, &RemoteFolderId("ARCH".into())).unwrap();
    ingest::apply_page(
        &mut account.store,
        arch,
        &page(vec![], "c-kept", false).unwrap(),
        &[],
        &ids(),
    )
    .unwrap();

    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();

    let same = ingest::folder_local_id(&account.store, &RemoteFolderId("ARCH".into())).unwrap();
    assert_eq!(
        same, arch,
        "the folder was recreated rather than un-retired"
    );
    assert_eq!(
        ingest::cursor_of(&account.store, arch).unwrap(),
        Some(Cursor(b"c-kept".to_vec()))
    );
}

#[test]
fn a_display_name_is_normalized_before_it_is_stored() {
    // NFR-54. A folder name is a provider-controlled string like any other, and a right-to-
    // left override in one would reorder the sidebar around it.
    let s = Scratch::new("normalized-folder");
    let account = s.open();
    ingest::reconcile_folders(
        &account.store,
        &[RemoteFolder {
            id: RemoteFolderId("F".into()),
            display_name: "Rece\u{202e}ipts".into(),
            special_use: None,
            parent: None,
            system: false,
        }],
    )
    .unwrap();
    let name: String = account
        .store
        .query_row(
            "SELECT display_name FROM folder WHERE remote_id = 'F'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(
        name, "Rece\u{202e}ipts",
        "the override reached the store raw"
    );
}
