//! #169: the Minimal tier's poll walks the inbox alone, and says when that was not everything.

use super::*;

/// An account that has discovered `folders` and watches every one of them.
fn watching(s: &Scratch, adapter: &Scripted) -> Account {
    let account = s.open();
    run::discover_folders(adapter, &account).unwrap();
    account
        .store
        .execute("UPDATE folder SET watched = 1", [])
        .unwrap();
    adapter.enumerated.set(0);
    account
}

fn poll(adapter: &Scripted, account: &mut Account) -> run::InboxWalk {
    let ids = ids();
    run::sync_inbox_held(adapter, &mut run::Direct { account, ids: &ids }, 1).unwrap()
}

#[test]
fn only_the_inbox_is_walked_and_no_folder_list_is_asked_for() {
    let s = Scratch::new("inbox-alone");
    let adapter = Scripted::new(vec![archive(), inbox()]).answering(
        vec![page(
            vec![present("m1", Provenance::Delivered)],
            "c1",
            false,
        )],
        vec![envelope("m1", "one", 100)],
    );
    let mut account = watching(&s, &adapter);

    let walk = poll(&adapter, &mut account);
    assert_eq!(*adapter.walked.borrow(), ["INBOX"]);
    assert_eq!(
        adapter.enumerated.get(),
        0,
        "a poll carried the folder list"
    );
    assert_eq!((walk.page.inserted, walk.page.delivered), (1, 1));
    assert!(!walk.whole, "a watched folder was left unread and not said");
}

#[test]
fn an_account_watching_only_its_inbox_has_been_walked_whole() {
    let s = Scratch::new("inbox-only-watched");
    let adapter = Scripted::new(vec![archive(), inbox()])
        .answering(vec![page(vec![], "c1", false)], Vec::new());
    let mut account = s.open();
    run::discover_folders(&adapter, &account).unwrap();
    assert!(poll(&adapter, &mut account).whole);
}

#[test]
fn an_inbox_nobody_watches_is_not_polled() {
    // FR-43: the watched set is the person's, and the tier narrows it rather than adding to it.
    let s = Scratch::new("inbox-unwatched");
    let adapter = Scripted::new(vec![archive(), inbox()]);
    let mut account = watching(&s, &adapter);
    let id = ingest::inbox(&account.store).unwrap().expect("an inbox");
    ingest::set_watched(&account.store, id, false).unwrap();
    assert!(!poll(&adapter, &mut account).whole);
    assert!(adapter.walked.borrow().is_empty());
}

#[test]
fn folders_are_enumerated_where_the_answer_is_needed() {
    // An account with no inbox yet has nothing to walk until it is discovered.
    let s = Scratch::new("inbox-undiscovered");
    let adapter =
        Scripted::new(vec![inbox()]).answering(vec![page(vec![], "c1", false)], Vec::new());
    let mut account = s.open();
    let walk = poll(&adapter, &mut account);
    assert_eq!((adapter.enumerated.get(), walk.discovered), (1, 1));
    assert_eq!(*adapter.walked.borrow(), ["INBOX"]);

    // And an adapter that has not read what its server says plans on a table that may be
    // wrong for this account until it does (#354).
    let s = Scratch::new("inbox-unrefined");
    let mut adapter = Scripted::new(vec![archive(), inbox()])
        .answering(vec![page(vec![], "c1", false)], Vec::new());
    adapter.refined = false;
    let mut account = watching(&s, &adapter);
    poll(&adapter, &mut account);
    assert_eq!(adapter.enumerated.get(), 1);
    assert_eq!(*adapter.walked.borrow(), ["INBOX"]);
}

#[test]
fn a_server_that_names_no_inbox_has_every_watched_folder_walked() {
    let s = Scratch::new("inbox-unnamed");
    let adapter =
        Scripted::new(vec![archive()]).answering(vec![page(vec![], "c1", false)], Vec::new());
    let mut account = watching(&s, &adapter);
    assert!(poll(&adapter, &mut account).whole);
    assert_eq!(*adapter.walked.borrow(), ["ARCH"]);
}
