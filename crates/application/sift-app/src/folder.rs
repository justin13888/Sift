//! FR-5 and D-83 — an account's folders, as a shell lists them (#196).
//!
//! Sync discovers folders into each account's store, and until this existed nothing read
//! them back out: a shell could not draw a folder, move a message to one, step between them,
//! or narrow a search to one. This is the one read every one of those goes through, so the
//! sidebar, the move picker and the search scope cannot disagree about what a folder is.
//!
//! # What is listed
//!
//! Every folder the provider still enumerates. A **retired** folder (D-83) is not: it is one
//! the provider stopped enumerating, so it is not somewhere a message can be moved to, and its
//! messages are already reachable through search and threads.
//!
//! The watched flag (FR-43) travels with each folder rather than filtering the list, because
//! the two consumers want different sets: a move may go to any folder the provider has, and a
//! list is worth drawing only for a folder whose mail Sift holds.
//!
//! # The order
//!
//! Folders with a special use first, in [`SpecialUse::ALL`]'s order, then the rest by display
//! name. **The role decides, never the name** — FR-5's "a locale table is a bug": an inbox
//! called `Posteingang` is still the inbox, and still first.

use sift_provider::adapter::SpecialUse;

use crate::OpenAccount;

/// One folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// D-83's local identity — the key, and what `Intent::MoveTo` carries. Meaningful only
    /// within the account it was read from.
    pub id: i64,
    /// What the provider calls it — normalized under NFR-54 when discovery wrote it, like
    /// every other string the provider supplies, so nothing here normalizes it again.
    pub name: String,
    /// FR-5's semantic role, where the provider declared one: the name
    /// [`sift_sync::ingest::special_use_name`] wrote into the store.
    pub role: Option<String>,
    /// Whether FR-43's watched set includes it — whether its mail is here to list.
    pub watched: bool,
}

/// Every folder of one account that the provider still enumerates, roles first.
///
/// # Errors
/// The store could not be read.
pub fn folders(account: &OpenAccount) -> Result<Vec<Folder>, String> {
    let mut stmt = account
        .store
        .store
        .prepare(
            "SELECT id, display_name, special_use, watched FROM folder
             WHERE retired = 0",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Folder {
                id: r.get(0)?,
                name: r.get(1)?,
                role: r.get::<_, Option<String>>(2)?.filter(|s| !s.is_empty()),
                watched: r.get::<_, i64>(3)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    out.sort_by(|a, b| {
        rank(a.role.as_deref())
            .cmp(&rank(b.role.as_deref()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

/// Whether `folder` is one of this account's folders that the provider still enumerates —
/// what a move's destination and a search's scope must be.
///
/// A folder identity is local to one account, so the same number names a different folder,
/// or none, in another. **This is the check that keeps a destination chosen in one account
/// from moving a message of another** into whatever that account happens to have numbered the
/// same.
///
/// # Errors
/// The store could not be read.
pub fn holds(account: &OpenAccount, folder: i64) -> Result<bool, String> {
    account
        .store
        .store
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM folder WHERE id = ?1 AND retired = 0)",
            rusqlite::params![folder],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n != 0)
        .map_err(|e| e.to_string())
}

/// Where a role sorts: its place in [`SpecialUse::ALL`], and after all of them for none.
fn rank(role: Option<&str>) -> usize {
    role.and_then(|r| {
        SpecialUse::ALL
            .iter()
            .position(|u| sift_sync::ingest::special_use_name(*u) == r)
    })
    .unwrap_or(SpecialUse::ALL.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;

    fn app() -> App {
        let mut app = App::new();
        app.add_account("mail", "rich").expect("add");
        let store = &app.account("mail").expect("open").store.store;
        for (id, remote, role, name, watched, retired) in [
            (2, "zeta", None, "Zeta", 0, 0),
            (3, "archive", Some("Archive"), "All Mail", 0, 0),
            (4, "alpha", None, "alpha", 1, 0),
            (5, "gone", None, "Gone", 0, 1),
            (6, "trash", Some("Trash"), "Bin", 0, 0),
        ] {
            store
                .execute(
                    "INSERT INTO folder (id, remote_id, special_use, display_name, watched,
                                         retired)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![id, remote, role, name, watched, retired],
                )
                .expect("folder");
        }
        app
    }

    #[test]
    fn roles_come_first_in_their_own_order_and_the_rest_by_name() {
        let app = app();
        let listed = folders(app.accounts().next().expect("one").1).expect("folders");
        let names: Vec<&str> = listed.iter().map(|f| f.name.as_str()).collect();
        // The inbox, the archive and the trash by role — whatever they are called — then the
        // rest alphabetically, regardless of case.
        assert_eq!(names, ["Inbox", "All Mail", "Bin", "alpha", "Zeta"]);
        assert_eq!(listed[0].role.as_deref(), Some("Inbox"));
        assert_eq!(listed[3].role, None);
        assert!(listed[0].watched && listed[3].watched && !listed[4].watched);
    }

    #[test]
    fn a_retired_folder_is_not_listed_and_is_not_somewhere_to_move_to() {
        let app = app();
        let account = app.accounts().next().expect("one").1;
        assert!(!folders(account).expect("folders").iter().any(|f| f.id == 5));
        assert!(!holds(account, 5).expect("holds"));
        assert!(holds(account, 6).expect("holds"));
        assert!(!holds(account, 99).expect("holds"), "a folder nobody has");
    }
}
