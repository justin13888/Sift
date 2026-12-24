//! Folders: mailboxes and their special use.

use super::*;

// ---------------------------------------------------------------------------
// 2. Folders.
// ---------------------------------------------------------------------------

#[test]
fn mailboxes_become_folders_with_their_special_use_from_the_role() {
    let j = jmap(account(&[]));
    let folders = j.enumerate_folders().unwrap();
    let of = |id: &str| folders.iter().find(|f| f.id.0 == id).unwrap();
    assert_eq!(of("a").special_use, Some(SpecialUse::Inbox));
    assert_eq!(of("b").special_use, Some(SpecialUse::Trash));
    assert_eq!(of("c").special_use, Some(SpecialUse::Spam));
    assert_eq!(of("h").special_use, Some(SpecialUse::Archive));
    // Named "Deleted Items" and "Junk Mail": the role decides, not the name.
    assert_eq!(of("b").display_name, "Deleted Items");
    assert_eq!(of("i").special_use, None);
    assert_eq!(folders.len(), 7);
}
