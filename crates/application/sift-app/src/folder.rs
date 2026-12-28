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
//! # The tree, and its order (#285)
//!
//! Folders nest as the provider nests them, and the list is the tree walked depth first: each
//! folder is followed by everything beneath it, and carries its depth and its parent so a shell
//! can draw the tree without rebuilding it.
//!
//! Within each level: folders with a special use first, in [`SpecialUse::ALL`]'s order; then
//! the provider's other standard folders; then the user's, by display name regardless of case.
//! **The role decides, never the name** — FR-5's "a locale table is a bug": an inbox called
//! `Posteingang` is still the inbox, and still first.
//!
//! The provider's nesting is attacker-influenced like everything else it says. A folder whose
//! parent chain loops back on itself is listed at the top rather than lost, and the walk never
//! recurses, so no depth the provider claims can exhaust the stack.
//!
//! # Unread counts
//!
//! Each folder carries how many of the messages Sift holds in it are unread, read through D-51's
//! overlay: a message marked read is counted read the moment it is marked, not once the server
//! has heard. Only the read state is overlaid. A pending move or archive still counts where the
//! server has the message until the next sync round moves it, which is a count briefly one too
//! high rather than a row the list shows and the count denies.
//!
//! The server's half is a row the store keeps for every folder (D-152), so reading it costs the
//! folders and not the mail. The overlay's half looks up each message with a pending change, and
//! a person can mark a whole mailbox read, so [`Listing`] takes those a bounded step at a time.

use std::collections::{BTreeMap, HashMap};

use sift_foundation::identity::{AccountId, LocalId};
use sift_foundation::shell_loop::assert_off;
use sift_mutations::queue::Overlay;
use sift_provider::adapter::SpecialUse;

use crate::OpenAccount;
use crate::budget::Budget;
use crate::pending::Pending;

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
    /// Whether the provider declares it one of its own standard folders, with a special use or
    /// without one.
    pub system: bool,
    /// The folder it is listed beneath, or `None` at the top. Always one listed before it.
    pub parent: Option<i64>,
    /// How deep it sits: zero at the top, one beneath a top-level folder, and so on.
    pub depth: u32,
    /// How many of the messages Sift holds in it are unread, the overlay applied.
    pub unread: u32,
}

/// Every folder of one account that the provider still enumerates, as a tree walked depth
/// first, each level in the module's order.
///
/// Read to the end without letting go of anything, for a caller that shares the application
/// with nobody. A shell's sidebar is read by the same [`Listing`], a step at a time.
///
/// # Errors
/// The store could not be read.
pub fn folders(account: &OpenAccount) -> Result<Vec<Folder>, String> {
    let mut listing = Listing::new(account);
    loop {
        if let Some(folders) = listing.step(account, u32::MAX)? {
            return Ok(folders);
        }
    }
}

/// One account's folders, being read in bounded steps (D-152).
#[derive(Debug)]
pub struct Listing {
    account: AccountId,
    /// The messages with a pending change, not yet looked up.
    pending: Vec<LocalId>,
    overlay: Pending,
    /// What the overlay makes of each folder's count, over what the server has.
    corrections: HashMap<i64, i64>,
}

impl Listing {
    #[must_use]
    pub fn new(account: &OpenAccount) -> Self {
        let mut overlay = Pending::default();
        Self {
            account: account.id,
            pending: overlay.overlay(account).iter().map(|(m, _)| m).collect(),
            overlay,
            corrections: HashMap::new(),
        }
    }

    /// Whose folders these are.
    #[must_use]
    pub const fn account(&self) -> AccountId {
        self.account
    }

    /// Look up at most `rows` of the messages with a pending change; once none is left, read
    /// the folders and answer. An account nothing is pending on is answered by the first step.
    ///
    /// A change that settles between two steps is counted as it was pending. The sync that
    /// settled it ends in a signal, and the next refresh reads it settled.
    ///
    /// # Errors
    /// The store could not be read.
    pub fn step(
        &mut self,
        account: &OpenAccount,
        rows: u32,
    ) -> Result<Option<Vec<Folder>>, String> {
        assert_off("the folder counts' store read");
        let mut budget = Budget::of(rows);
        while !self.pending.is_empty()
            && let Some(rows) = budget.take()
        {
            let left = self.pending.len().saturating_sub(rows as usize);
            let some = self.pending.split_off(left);
            correct(
                account,
                self.overlay.overlay(account),
                &some,
                &mut self.corrections,
            )?;
        }
        if !self.pending.is_empty() {
            return Ok(None);
        }
        let mut listed = held(account)?;
        for folder in &mut listed {
            if let Some(by) = self.corrections.get(&folder.id) {
                let unread = i64::from(folder.unread).saturating_add(*by).max(0);
                folder.unread = u32::try_from(unread).unwrap_or(u32::MAX);
            }
        }
        Ok(Some(tree(listed)))
    }
}

/// The folders the provider still enumerates, in no order, each with the server's unread count.
fn held(account: &OpenAccount) -> Result<Vec<Folder>, String> {
    let mut stmt = account
        .store
        .store
        .prepare(
            "SELECT f.id, f.display_name, f.special_use, f.watched, f.system, f.parent_id, u.unread
             FROM folder f JOIN folder_unread u ON u.folder_id = f.id
             WHERE f.retired = 0",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map([], |r| {
        Ok(Folder {
            id: r.get(0)?,
            name: r.get(1)?,
            role: r.get::<_, Option<String>>(2)?.filter(|s| !s.is_empty()),
            watched: r.get::<_, i64>(3)? != 0,
            system: r.get::<_, i64>(4)? != 0,
            parent: r.get(5)?,
            depth: 0,
            unread: u32::try_from(r.get::<_, i64>(6)?.max(0)).unwrap_or(u32::MAX),
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<_, _>>()
    .map_err(|e| e.to_string())
}

/// Order `listed` as a tree, depth first, each level sorted by [`order`].
///
/// A parent that is not listed, or that is the folder itself, is the top. A folder the walk
/// from the top never reaches sits on a cycle; the first of those in [`order`] is taken as a
/// top of its own and walked from, which lists every folder exactly once.
fn tree(mut listed: Vec<Folder>) -> Vec<Folder> {
    listed.sort_by(order);
    let known: HashMap<i64, usize> = listed.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    let mut children: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
    for (i, folder) in listed.iter().enumerate() {
        let parent = folder
            .parent
            .and_then(|p| known.get(&p).copied())
            .filter(|p| *p != i);
        // Indices ascend in `order`, so each level is pushed already sorted.
        children.entry(parent).or_default().push(i);
    }

    let mut placed = vec![false; listed.len()];
    let mut walk: Vec<(usize, Option<i64>, u32)> = Vec::with_capacity(listed.len());
    let mut walk_from = |start: Vec<(usize, Option<i64>, u32)>, placed: &mut Vec<bool>| {
        // An explicit stack, reversed so the first child pops first.
        let mut stack: Vec<(usize, Option<i64>, u32)> = start.into_iter().rev().collect();
        while let Some((i, parent, depth)) = stack.pop() {
            if placed[i] {
                continue;
            }
            placed[i] = true;
            walk.push((i, parent, depth));
            if let Some(under) = children.get(&Some(i)) {
                let id = listed[i].id;
                stack.extend(under.iter().rev().map(|c| (*c, Some(id), depth + 1)));
            }
        }
    };
    let tops = children.get(&None).cloned().unwrap_or_default();
    walk_from(
        tops.into_iter().map(|i| (i, None, 0)).collect(),
        &mut placed,
    );
    // What remains sits on a cycle. Each is lifted to the top in order.
    for i in 0..listed.len() {
        if !placed[i] {
            walk_from(vec![(i, None, 0)], &mut placed);
        }
    }

    let mut slots: Vec<Option<Folder>> = listed.into_iter().map(Some).collect();
    walk.into_iter()
        .filter_map(|(i, parent, depth)| slots[i].take().map(|f| Folder { parent, depth, ..f }))
        .collect()
}

/// One level's order: special uses in FR-5's order, the provider's other standard folders,
/// then the user's — each by name regardless of case, and by identity where names tie.
fn order(a: &Folder, b: &Folder) -> core::cmp::Ordering {
    rank(a.role.as_deref())
        .cmp(&rank(b.role.as_deref()))
        .then_with(|| b.system.cmp(&a.system))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.id.cmp(&b.id))
}

/// Add to `corrections` what D-51's overlay makes of each of `messages`: one more unread, or
/// one fewer, in every folder it is in, where the user's last word differs from the server's.
fn correct(
    account: &OpenAccount,
    overlay: &Overlay,
    messages: &[LocalId],
    corrections: &mut HashMap<i64, i64>,
) -> Result<(), String> {
    if messages.is_empty() {
        return Ok(());
    }
    let mut placed = account
        .store
        .store
        .prepare_cached(
            "SELECT l.folder_id, m.flags FROM message m
             JOIN message_location l ON l.message_id = m.id
             WHERE m.id = ?1",
        )
        .map_err(|e| e.to_string())?;
    for message in messages {
        let Some(now_unread) = crate::rows::overlay_read_state(overlay.for_message(*message))
        else {
            continue;
        };
        let rows = placed
            .query_map([message.to_bytes().to_vec()], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (folder, flags) = row.map_err(|e| e.to_string())?;
            let was_unread = !sift_store::flags::is_read(flags);
            if was_unread != now_unread {
                *corrections.entry(folder).or_default() += if now_unread { 1 } else { -1 };
            }
        }
    }
    Ok(())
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

    /// `(name, depth, parent)` for every folder listed.
    fn shape(app: &App) -> Vec<(String, u32, Option<i64>)> {
        folders(app.accounts().next().expect("one").1)
            .expect("folders")
            .into_iter()
            .map(|f| (f.name, f.depth, f.parent))
            .collect()
    }

    #[test]
    fn folders_nest_as_the_provider_nests_them_each_level_in_its_own_order() {
        // #285: a nested folder follows its parent, each level sorts on its own, and a standard
        // folder with no special use sits between the special uses and the user's folders.
        let mut app = app();
        app.account("mail")
            .expect("open")
            .store
            .store
            .execute_batch(
                "UPDATE folder SET parent_id = 4 WHERE id = 2;
                 INSERT INTO folder (id, remote_id, display_name, system)
                     VALUES (7, 'tab', 'Updates', 1);
                 INSERT INTO folder (id, remote_id, display_name, parent_id)
                     VALUES (8, 'b', 'beta', 4), (9, 'deep', 'Deep', 8);",
            )
            .expect("tree");
        let owned = |n: &str, d: u32, p: Option<i64>| (n.to_owned(), d, p);
        assert_eq!(
            shape(&app),
            [
                owned("Inbox", 0, None),
                owned("All Mail", 0, None),
                owned("Bin", 0, None),
                owned("Updates", 0, None),
                owned("alpha", 0, None),
                owned("beta", 1, Some(4)),
                owned("Deep", 2, Some(8)),
                owned("Zeta", 1, Some(4)),
            ]
        );
    }

    #[test]
    fn a_parent_chain_that_loops_lists_every_folder_once() {
        // The provider's nesting is attacker-influenced. A loop must neither lose its folders
        // nor list them forever.
        let mut app = app();
        app.account("mail")
            .expect("open")
            .store
            .store
            .execute_batch(
                "UPDATE folder SET parent_id = 4 WHERE id = 2;
                 UPDATE folder SET parent_id = 2 WHERE id = 4;
                 UPDATE folder SET parent_id = 6 WHERE id = 6;
                 UPDATE folder SET parent_id = 5 WHERE id = 3;",
            )
            .expect("loops");
        let listed = shape(&app);
        assert_eq!(listed.len(), 5, "{listed:?}");
        // A parent that is itself, or retired, is the top; the two-folder loop is lifted at the
        // first of its folders in order, with the other beneath it.
        assert!(listed.contains(&("Bin".to_owned(), 0, None)), "{listed:?}");
        assert!(
            listed.contains(&("All Mail".to_owned(), 0, None)),
            "{listed:?}"
        );
        assert!(
            listed.contains(&("alpha".to_owned(), 0, None)),
            "{listed:?}"
        );
        assert!(
            listed.contains(&("Zeta".to_owned(), 1, Some(4))),
            "{listed:?}"
        );
    }

    #[test]
    fn unread_counts_what_is_held_unread_and_a_pending_mark_counts_at_once() {
        use sift_mutations::intent::Intent;
        let mut app = app();
        let account = app.account("mail").expect("open");
        for n in 1..=3 {
            crate::insert_message(account, LocalId::from_u128(n), "new", 100).expect("insert");
        }
        account
            .store
            .store
            .execute(
                "UPDATE message SET flags = 1 WHERE id = ?1",
                rusqlite::params![LocalId::from_u128(3).to_bytes().to_vec()],
            )
            .expect("read");
        let inbox =
            |app: &mut App| folders(app.account("mail").expect("open")).expect("folders")[0].unread;
        assert_eq!(inbox(&mut app), 2);

        let account = app.account("mail").expect("open");
        account
            .queue
            .enqueue(1, LocalId::from_u128(1), Intent::MarkRead, 0);
        account
            .queue
            .enqueue(2, LocalId::from_u128(3), Intent::MarkUnread, 0);
        // One read, one unread again: the same total, by two different messages.
        assert_eq!(inbox(&mut app), 2);
        let account = app.account("mail").expect("open");
        account
            .queue
            .enqueue(3, LocalId::from_u128(2), Intent::MarkRead, 0);
        assert_eq!(inbox(&mut app), 1);
    }

    #[test]
    fn a_folder_read_looks_up_no_more_than_its_step() {
        // D-152: a person can mark a whole mailbox read, and the lookup of what is pending is
        // the one part of this read that grows with that.
        use sift_mutations::intent::Intent;
        let mut app = app();
        let account = app.account("mail").expect("open");
        for n in 1..=7 {
            let id = LocalId::from_u128(n);
            crate::insert_message(account, id, "new", 100).expect("insert");
            account.queue.enqueue(n, id, Intent::MarkRead, 0);
        }
        let mut listing = Listing::new(account);
        for _ in 0..2 {
            assert!(listing.step(account, 3).expect("step").is_none());
        }
        let folders = listing.step(account, 3).expect("step").expect("the last");
        assert_eq!(folders[0].unread, 0);
        assert_eq!(folders, super::folders(account).expect("at once"));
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
    #[test]
    fn what_is_pending_is_gone_through_once_however_many_steps_it_takes() {
        // D-152: as a smart folder's count, whose steps are bounded the same way.
        let mut app = app();
        let account = app.account("mail").expect("open");
        for n in 0..40_u64 {
            let id = account.ids.next();
            crate::insert_message(account, id, "new", n).expect("insert");
            account.queue.enqueue(
                u128::from(n) + 1,
                id,
                sift_mutations::intent::Intent::MarkRead,
                0,
            );
        }
        let mut listing = Listing::new(account);
        let mut steps = 1;
        let listed = loop {
            if let Some(listed) = listing.step(account, 4).expect("step") {
                break listed;
            }
            steps += 1;
        };
        assert!(steps > 5, "too few steps to tell");
        assert_eq!(listing.overlay.made(), 1);
        assert!(listed.iter().all(|f| f.unread == 0), "{listed:?}");
    }
}
