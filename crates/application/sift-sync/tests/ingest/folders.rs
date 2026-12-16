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

/// A user folder, beneath `parent` where one is named.
fn nested(id: &str, parent: Option<&str>) -> RemoteFolder {
    RemoteFolder {
        id: RemoteFolderId(id.into()),
        display_name: id.into(),
        special_use: None,
        parent: parent.map(|p| RemoteFolderId(p.into())),
        system: false,
    }
}

/// `(remote id, parent's remote id, system)` for every folder, by remote id.
fn tree(store: &rusqlite::Connection) -> Vec<(String, Option<String>, i64)> {
    let mut stmt = store
        .prepare(
            "SELECT f.remote_id, p.remote_id, f.system FROM folder f
             LEFT JOIN folder p ON p.id = f.parent_id ORDER BY f.remote_id",
        )
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_tree_is_the_providers_own_and_a_child_listed_before_its_parent_still_nests() {
    // #285. Parents are named by the provider's identifier and stored by D-83's local one, so a
    // child enumerated ahead of its parent must still find it.
    let s = Scratch::new("tree");
    let account = s.open();
    let mut special = archive();
    special.system = false;
    let flagged = RemoteFolder {
        system: true,
        ..nested("STARRED", None)
    };
    ingest::reconcile_folders(
        &account.store,
        &[
            nested("child", Some("parent")),
            nested("parent", None),
            nested("orphan", Some("hidden-root")),
            nested("self", Some("self")),
            inbox(),
            special,
            flagged,
        ],
    )
    .unwrap();
    assert_eq!(
        tree(&account.store),
        [
            ("ARCH".to_owned(), None, 1),
            ("INBOX".to_owned(), None, 1),
            ("STARRED".to_owned(), None, 1),
            ("child".to_owned(), Some("parent".to_owned()), 0),
            ("orphan".to_owned(), None, 0),
            ("parent".to_owned(), None, 0),
            ("self".to_owned(), None, 0),
        ],
        "a special use is standard whatever the adapter said; a hidden root, or the folder \
         itself, is the top"
    );

    // The parent goes, and its child rises to the top rather than naming a retired folder.
    ingest::reconcile_folders(&account.store, &[nested("child", Some("parent")), inbox()]).unwrap();
    let child = tree(&account.store)
        .into_iter()
        .find(|(id, ..)| id == "child")
        .unwrap();
    assert_eq!(child.1, None);
}
