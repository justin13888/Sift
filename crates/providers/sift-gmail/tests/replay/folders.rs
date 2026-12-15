//! Folders: labels, special use through the provider's own identifiers, and the tag axis by name.

use super::*;

// ---------------------------------------------------------------------------
// 1. Folders.
// ---------------------------------------------------------------------------

#[test]
fn labels_become_folders_and_the_other_two_axes_do_not() {
    let g = gmail(account());
    let folders = g.enumerate_folders().unwrap();
    let ids: Vec<&str> = folders.iter().map(|f| f.id.0.as_str()).collect();
    assert_eq!(ids, ["INBOX", "SENT", "TRASH", "SPAM", "CATEGORY_UPDATES"]);
    assert!(
        !ids.contains(&"UNREAD") && !ids.contains(&"STARRED"),
        "a per-message state became a folder"
    );
    assert!(!ids.contains(&"Label_11"), "a user tag became a folder");
}

#[test]
fn special_use_resolves_through_the_providers_own_identifiers() {
    let g = gmail(account());
    let folders = g.enumerate_folders().unwrap();
    let of = |id: &str| {
        folders
            .iter()
            .find(|f| f.id.0 == id)
            .and_then(|f| f.special_use)
    };
    assert_eq!(of("INBOX"), Some(SpecialUse::Inbox));
    assert_eq!(of("TRASH"), Some(SpecialUse::Trash));
    assert_eq!(of("SPAM"), Some(SpecialUse::Spam));
    // Archiving here is removing a label, so there is no archive folder to find.
    assert_eq!(of("CATEGORY_UPDATES"), None);
}

#[test]
fn the_tag_axis_is_reported_by_name_rather_than_by_identifier() {
    let g = gmail(account());
    // FR-37's affordance shows names; the wire takes identifiers, and only the adapter
    // holds the mapping between them.
    assert_eq!(
        g.tags().unwrap(),
        vec!["IMPORTANT".to_owned(), "Receipts".to_owned()]
    );
}
