//! Folders, and FR-5's special use through well-known names.

use super::*;

// ---------------------------------------------------------------------------
// 1. Folders, and FR-5's special use through well-known names.
// ---------------------------------------------------------------------------

#[test]
fn every_folder_is_walked_across_pages_and_down_into_children() {
    let mut r = Replay::new();
    with_folders(&mut r);
    r.on("POST", BATCH, WELL_KNOWN);
    let g = graph(r);
    let folders = g.enumerate_folders().unwrap();
    let ids: Vec<&str> = folders.iter().map(|f| f.id.0.as_str()).collect();
    assert_eq!(
        ids,
        [
            "AAMk-inbox",
            "AAMk-archive",
            "AAMk-sent",
            "AAMk-deleted",
            "AAMk-junk",
            "AAMk-drafts",
            "AAMk-projects",
            "AAMk-user-archive",
            "AAMk-projects-2026",
        ]
    );
}

#[test]
fn special_use_resolves_through_well_known_names_and_never_through_a_display_name() {
    let mut r = Replay::new();
    with_folders(&mut r);
    r.on("POST", BATCH, WELL_KNOWN);
    let g = graph(r);
    let folders = g.enumerate_folders().unwrap();
    let of = |id: &str| {
        folders
            .iter()
            .find(|f| f.id.0 == id)
            .and_then(|f| f.special_use)
    };
    // Localized names, resolved without a locale table.
    assert_eq!(of("AAMk-inbox"), Some(SpecialUse::Inbox));
    assert_eq!(of("AAMk-archive"), Some(SpecialUse::Archive));
    assert_eq!(of("AAMk-deleted"), Some(SpecialUse::Trash));
    assert_eq!(of("AAMk-junk"), Some(SpecialUse::Spam));
    assert_eq!(of("AAMk-sent"), Some(SpecialUse::Sent));
    assert_eq!(of("AAMk-drafts"), Some(SpecialUse::Drafts));
    // A user's own folder named "Archive" is not the archive.
    assert_eq!(of("AAMk-user-archive"), None);
    assert_eq!(of("AAMk-projects-2026"), None);

    // One batch, one element per well-known name, answered out of order and still matched.
    let sent = batches_sent(&g);
    assert_eq!(sent.len(), 1);
    let urls: Vec<&str> = sent[0].iter().map(|(_, u, _)| u.as_str()).collect();
    assert_eq!(
        urls,
        [
            "/me/mailFolders/inbox?$select=id",
            "/me/mailFolders/archive?$select=id",
            "/me/mailFolders/sentitems?$select=id",
            "/me/mailFolders/deleteditems?$select=id",
            "/me/mailFolders/junkemail?$select=id",
            "/me/mailFolders/drafts?$select=id",
        ]
    );
}

#[test]
fn a_well_known_name_the_account_lacks_resolves_to_nothing_rather_than_a_guess() {
    let mut r = Replay::new();
    with_folders(&mut r);
    let not_found = serde_json::json!({"error":{"code":"ErrorItemNotFound","message":"x"}});
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (0, 200, serde_json::json!({"id":"AAMk-inbox"})),
            (1, 404, not_found),
            (2, 200, serde_json::json!({"id":"AAMk-sent"})),
            (3, 200, serde_json::json!({"id":"AAMk-deleted"})),
            (4, 200, serde_json::json!({"id":"AAMk-junk"})),
            (5, 200, serde_json::json!({"id":"AAMk-drafts"})),
        ]),
    );
    let g = graph(r);
    let folders = g.enumerate_folders().unwrap();
    assert!(
        folders
            .iter()
            .all(|f| f.special_use != Some(SpecialUse::Archive)),
        "an archive was guessed at"
    );
}

#[test]
fn a_paging_link_that_loops_back_is_not_followed_forever() {
    let mut r = Replay::new();
    let looping = serde_json::to_vec(&serde_json::json!({
        "value": [{"id":"AAMk-inbox","displayName":"Inbox","childFolderCount":0}],
        "@odata.nextLink": format!("https://graph.microsoft.com{}", wire::rooted(&wire::folders_target())),
    }))
    .unwrap();
    r.on("GET", &wire::rooted(&wire::folders_target()), &looping);
    r.on("POST", BATCH, WELL_KNOWN);
    let g = graph(r);
    assert_eq!(g.enumerate_folders().unwrap().len(), 1);
    assert_eq!(
        g.transport()
            .count_of("GET", &wire::rooted(&wire::folders_target())),
        1
    );
}
