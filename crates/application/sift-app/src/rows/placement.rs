//! Where a message is once what is pending on it has been carried out, and so what an archive, a
//! delete or a move takes it out of, or whether it changes anything (#482, FR-15, D-51).
//!
//! The store has where the provider last said a message is. A person who has moved it since sees it
//! moved, and an undo of what they do next has to put it back there. So the stored locations are
//! taken through each pending intent, by what the account declares and the roles of its folders.
//!
//! **Two kinds of account.** On most a move leaves a message in its destination and nowhere else.
//! On one whose locations are labels, a move takes away the inbox, the bin and spam, and leaves
//! what says something else about the message, such as that it was sent. That account is known by
//! what it declares: archiving there only removes the inbox, and it has no archive to put the
//! message in. One that must keep every message somewhere declares the first and has the second.
//!
//! **What the store does not say.** A move that was not needed does no harm, and one that was needed
//! and not made loses what the person did. So a message is already where it would go only where that
//! is known, and otherwise the move is made. A location is known from a pending change that put the
//! message there, or from the store where a sync keeps that folder current. The store alone is not
//! enough: a server search writes where it found a message, in folders no sync reads, and nothing
//! takes that away when the message leaves. Nor is it enough that the store does not have a message
//! in the inbox, the bin or spam, until that folder has been read to its end. And after a restart
//! the store is not believed at all until a whole sync, as for a pair of opposite changes (#483).
//! The read, flag and tag state of a message is believed on the same terms
//! ([`Folders::keeps_state`]).
//!
//! An origin is held to less, because an undo has to put the message somewhere: it is where the
//! store and what is pending have the message, known or not. The undo to one that is not known is a
//! move like any other, so it is made.

use std::collections::{BTreeMap, BTreeSet};

use sift_foundation::identity::LocalId;
use sift_mutations::intent::Intent;
use sift_provider::capability::{ArchiveSemantics, LocationCardinality};

use crate::OpenAccount;
use crate::pending::Pending;

/// What an archive, a delete or a move does to one message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Moved {
    /// The message is known to be where it would be put, so there is nothing to do.
    pub already_there: bool,
    /// Where it is taken out of, which is where its compensation puts it back. `None` where it is
    /// in no folder the provider still enumerates, or where it is cannot be said.
    pub origin: Option<i64>,
}

/// What a folder is, as far as where a message goes and comes back to depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Inbox,
    /// No special use: somewhere a person files mail, or a tab of the inbox.
    Plain,
    Archive,
    Trash,
    Spam,
    Other,
}

impl Role {
    /// From the name `sift_sync::ingest::special_use_name` writes.
    fn named(name: Option<&str>) -> Self {
        match name {
            None | Some("") => Self::Plain,
            Some("Inbox") => Self::Inbox,
            Some("Archive") => Self::Archive,
            Some("Trash") => Self::Trash,
            Some("Spam") => Self::Spam,
            Some(_) => Self::Other,
        }
    }

    /// FR-15's order for an origin, below the inbox. A folder with no special use before one with
    /// a role, because that is a place somebody filed the message; trash and spam last, since a
    /// message in one of them and anywhere else is on its way out of the other.
    const fn rank(self) -> u8 {
        match self {
            Self::Inbox => 0,
            Self::Plain => 1,
            Self::Archive | Self::Other => 2,
            Self::Trash | Self::Spam => 3,
        }
    }
}

/// An account's folders, read once for a whole gesture.
#[derive(Debug)]
pub struct Folders {
    /// Every folder, and `None` for one that is retired: the provider no longer has it, so a
    /// message is neither in it nor to be put back there (D-83).
    roles: BTreeMap<i64, Option<Role>>,
    archive: ArchiveSemantics,
    /// Those a sync reads the changes of: watched, and live.
    walked: BTreeSet<i64>,
    /// Those in which the store having a message means that it is there: the same, and none while
    /// the store may be behind.
    current: BTreeSet<i64>,
    /// The inbox, the bin and spam, where the store not having a message there does not mean that
    /// it is not: any that is not current, or whose history has not been read to its end.
    unread: BTreeSet<i64>,
    /// Whether a message is in one folder only, so that knowing where it is says where it is not.
    one_each: bool,
}

impl Folders {
    /// `None` where the store could not be read.
    #[must_use]
    pub fn of(account: &OpenAccount) -> Option<Self> {
        let mut stmt = account
            .store
            .store
            // A storage budget that stopped the history short leaves the place it stopped at (#357).
            .prepare_cached(
                "SELECT f.id, f.special_use, f.retired,
                        f.watched = 1 AND s.state IS 'Live',
                        s.backfill_position IS NOT NULL
                 FROM folder f LEFT JOIN folder_sync_state s ON s.folder_id = f.id",
            )
            .ok()?;
        let mut read = Self {
            roles: BTreeMap::new(),
            archive: account.capabilities.archive,
            walked: BTreeSet::new(),
            current: BTreeSet::new(),
            unread: BTreeSet::new(),
            one_each: account.capabilities.location_cardinality == LocationCardinality::ExactlyOne,
        };
        let mut rows = stmt.query([]).ok()?;
        while let Some(r) = rows.next().ok()? {
            let folder: i64 = r.get(0).ok()?;
            let name: Option<String> = r.get(1).ok()?;
            let retired: bool = r.get(2).ok()?;
            let role = (!retired).then(|| Role::named(name.as_deref()));
            read.roles.insert(folder, role);
            let walked: bool = r.get(3).ok()?;
            if walked {
                read.walked.insert(folder);
            }
            let current = walked && !account.queue.is_behind();
            if current {
                read.current.insert(folder);
            }
            let short: bool = r.get(4).ok()?;
            let shows = matches!(role, Some(Role::Inbox | Role::Trash | Role::Spam));
            if shows && (short || !current) {
                read.unread.insert(folder);
            }
        }
        Some(read)
    }

    fn role(&self, folder: i64) -> Option<Role> {
        self.roles.get(&folder).copied().flatten()
    }

    fn with(&self, role: Role) -> Option<i64> {
        let mut found = self.roles.iter().filter(|(_, r)| **r == Some(role));
        found.next().map(|(id, _)| *id)
    }

    /// Whether locations are labels here, which a move does not clear.
    fn are_labels(&self) -> bool {
        self.archive == ArchiveSemantics::RemoveFromInbox && self.with(Role::Archive).is_none()
    }

    /// Where the store has `message`, less the folders that are retired. `None` where it has no
    /// such message, could not be read, or names a folder that came after these were read.
    fn stored(&self, store: &rusqlite::Connection, message: LocalId) -> Option<BTreeSet<i64>> {
        let mut stmt = store
            .prepare_cached(
                "SELECT l.folder_id FROM message m
                 LEFT JOIN message_location l ON l.message_id = m.id
                 WHERE m.id = ?1",
            )
            .ok()?;
        let rows = stmt
            .query_map([message.to_bytes().to_vec()], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .ok()?;
        let mut known = false;
        let mut at = BTreeSet::new();
        for folder in rows {
            known = true;
            if let Some(folder) = folder.ok()?
                && self.roles.get(&folder)?.is_some()
            {
                at.insert(folder);
            }
        }
        known.then_some(at)
    }

    /// Whether the read, flag and tag state the store has of `message` is the provider's latest:
    /// a sync keeps at least one folder it is in current (#498). One is enough whatever else it
    /// is in, because a folder's delta reports a change to the state of a message there, and the
    /// state is the message's and not the folder's. Nor need the folder have been read to its
    /// end: that is asked before saying where a message is *not*.
    pub(crate) fn keeps_state(&self, store: &rusqlite::Connection, message: LocalId) -> bool {
        self.stored(store, message)
            .is_some_and(|at| !at.is_disjoint(&self.current))
    }

    /// Whether the next sync will report a change to the state of `message`. Unlike
    /// [`keeps_state`](Self::keeps_state), that is so while the store may still be behind.
    pub(crate) fn is_walked(&self, store: &rusqlite::Connection, message: LocalId) -> bool {
        self.stored(store, message)
            .is_some_and(|at| !at.is_disjoint(&self.walked))
    }

    /// Where a message that is `at` is once `intent` is carried out. `None` where that cannot be
    /// said, as where the account shows no folder in the role the intent names.
    fn after(&self, at: Option<BTreeSet<i64>>, intent: &Intent) -> Option<BTreeSet<i64>> {
        let into = |folder: Option<i64>| {
            let folder = folder.filter(|folder| self.role(*folder).is_some())?;
            let mut left = if self.are_labels() {
                self.without(at.clone()?, &[Role::Inbox, Role::Trash, Role::Spam])
            } else {
                BTreeSet::new()
            };
            left.insert(folder);
            Some(left)
        };
        match intent {
            Intent::MoveTo { folder } => into(Some(*folder)),
            Intent::DeleteToTrash => into(self.with(Role::Trash)),
            Intent::ReportJunk => into(self.with(Role::Spam)),
            Intent::Archive => match self.archive {
                ArchiveSemantics::MoveToSpecialUse => into(self.with(Role::Archive)),
                ArchiveSemantics::RemoveFromInbox => {
                    let mut left = self.without(at?, &[Role::Inbox]);
                    left.extend(self.with(Role::Archive));
                    Some(left)
                }
                ArchiveSemantics::None => None,
            },
            // Certain to lift only spam where locations are labels.
            Intent::ReportNotJunk if self.are_labels() => {
                let mut left = self.without(at?, &[Role::Spam]);
                left.insert(self.with(Role::Inbox)?);
                Some(left)
            }
            Intent::ReportNotJunk => into(self.with(Role::Inbox)),
            Intent::PermanentlyDelete
            | Intent::MarkRead
            | Intent::MarkUnread
            | Intent::Flag
            | Intent::Unflag
            | Intent::AddTag { .. }
            | Intent::RemoveTag { .. } => at,
        }
    }

    fn without(&self, mut at: BTreeSet<i64>, roles: &[Role]) -> BTreeSet<i64> {
        at.retain(|folder| !self.role(*folder).is_some_and(|role| roles.contains(&role)));
        at
    }
}

/// What `intent` does to where `message` is, with what is pending on it carried out first. `None`
/// for an intent that is not an archive, a delete to trash or a move.
///
/// **The origin is the inbox, where the message is in it.** On an account whose archive semantics
/// are remove from inbox, that is the one location archive takes away, and on any account it is
/// where triage happens. A message in the inbox is often in another location too — an inbox tab is
/// a folder of its own (#298) — and undoing an archive into the tab would leave it out of the
/// inbox (#315). Elsewhere it is a location the intent takes the message out of before one it
/// leaves it in, then by [`Role::rank`]. The local identifier only breaks a tie, so the answer is
/// stable.
#[must_use]
pub fn moved(
    account: &OpenAccount,
    pending: &mut Pending,
    folders: &Folders,
    message: LocalId,
    intent: &Intent,
) -> Option<Moved> {
    if !matches!(
        intent,
        Intent::Archive | Intent::DeleteToTrash | Intent::MoveTo { .. }
    ) {
        return None;
    }
    let pending = pending.overlay(account).for_message(message);
    let Some(stored) = folders.stored(&account.store.store, message) else {
        return Some(Moved::default());
    };
    // To the end even where one change leaves it nowhere that can be said: a later one may again.
    let carried = |at| pending.iter().fold(at, |at, i| folders.after(at, i));
    let unmoved = |at| {
        let at = carried(Some(at));
        at.is_some() && folders.after(at.clone(), intent) == at
    };
    // It is somewhere between the locations that are known and all those it may be in. Where the
    // intent changes nothing about either, it changes nothing.
    let known: BTreeSet<i64> = stored.intersection(&folders.current).copied().collect();
    let mut possible = stored.clone();
    if !folders.one_each || known.is_empty() {
        possible.extend(&folders.unread);
    }
    let already_there = (folders.one_each || folders.with(Role::Inbox).is_some())
        && unmoved(known)
        && unmoved(possible);
    let Some(before) = carried(Some(stored)) else {
        return Some(Moved::default());
    };
    let after = folders.after(Some(before.clone()), intent);
    let origin = before
        .iter()
        .filter_map(|folder| Some((*folder, folders.role(*folder)?)))
        .min_by_key(|(folder, role)| {
            let stays = after.as_ref().is_some_and(|after| after.contains(folder));
            (*role != Role::Inbox, stays, role.rank(), *folder)
        })
        .map(|(folder, _)| folder);
    Some(Moved {
        already_there,
        origin,
    })
}

#[cfg(test)]
mod tests;
