//! FR-6's list row, read out of the store and **through** the overlay.
//!
//! D-51 is the rule that makes this more than a query: everything the user sees reads through
//! the pending overlay. A read path that forgets shows the server's opinion instead of the
//! user's — a message the user archived a moment ago reappears, which is the single most
//! visible way an optimistic client can betray the person using it.
//!
//! The ordering is D-55's: the **server-assigned received time**, newest first, with identity
//! breaking ties. Not the `Date` header, which is the sender's claim and is carried beside it
//! for display only.

use sift_foundation::identity::{AccountId, LocalId};
use sift_mutations::queue::Overlay;
use sift_provider::capability::{ArchiveSemantics, TagIdentity};

use crate::OpenAccount;
use crate::pending::Pending;

mod placement;
mod tag;
mod walk;
pub use placement::{Folders, Moved, moved};
pub use tag::{same_tag, tag_value};
pub use walk::{Listed, Place, Walk, newest_first, rows_of};
pub(crate) use walk::{identity, literal, rows_through};

/// One row of the message list.
///
/// The fields are FR-6's, and they travel together as one record rather than being fetched
/// per field: D-66 excluded the per-field accessor arithmetically, at ten fields against
/// NFR-6's 10,000-row fling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    pub id: LocalId,
    pub account: AccountId,
    /// D-55's sort key. Server-assigned.
    pub received_millis: u64,
    /// The sender's `Date` header. **Displayed only.**
    pub origination_millis: u64,
    pub sender: String,
    pub subject: String,
    pub snippet: String,
    pub unread: bool,
    pub flagged: bool,
    pub has_attachments: bool,
    /// D-44's corroborating digest, used at display time to mark cross-account duplicates.
    pub digest: u64,
    /// How many messages the thread holds. One for a message that is its own thread.
    pub thread_count: u32,
    /// The intents standing against this row that the provider has not yet applied — D-51's
    /// overlay, named so a shell can say *why* a row looks the way it does.
    pub pending: Vec<&'static str>,
    /// D-38's correction (#334): a provider refused one of Sift's own writes to this message,
    /// and settling the refusal put the row back where the server has it. Held until the
    /// reader has rendered the message or a gesture changes it again, so a shell can mark the row
    /// by a means reduced motion does not suppress. A fact, not a string: the shell words the
    /// mark (D-56).
    pub corrected: bool,
}

/// Read one account's rows, in D-55's order, through the overlay.
///
/// A row every pending intent removes from view is **absent**, not marked: that is NFR-7's
/// optimistic feedback, and it happens here rather than in a shell so that both shells cannot
/// disagree about it.
///
/// # Errors
/// The store could not be read.
pub fn message_rows(account: &OpenAccount, limit: u32) -> Result<Vec<MessageRow>, String> {
    whole(account, Listed::All, limit)
}

/// One list, read to the end without letting go of anything — for a caller that shares the
/// application with nobody. A shell's list is read by the same [`Walk`], a step at a time.
fn whole(account: &OpenAccount, listed: Listed, limit: u32) -> Result<Vec<MessageRow>, String> {
    let step = u32::try_from(sift_foundation::limits::L59_READ_STEP_ROWS).unwrap_or(u32::MAX);
    let places = Walk::new(listed.clone(), limit).finish(account, step)?;
    let ids: Vec<LocalId> = places.iter().map(|p| p.id).collect();
    let mut rows = rows_of(account, &mut Pending::default(), &listed, &ids)?;
    rows.sort_by(newest_first);
    Ok(rows)
}

/// One folder's rows, in the same order and through the same overlay as [`message_rows`] —
/// the list a shell draws when a folder is selected (#196).
///
/// **A message is in the folder where the store records it there**, which is the provider's
/// last word plus nothing: a move the user made that has not settled hides the row here as it
/// does in every other view (D-51), and it appears in the destination once the provider has
/// applied it and sync has recorded where it went.
///
/// # Errors
/// The store could not be read.
pub fn folder_rows(
    account: &OpenAccount,
    folder: i64,
    limit: u32,
) -> Result<Vec<MessageRow>, String> {
    whole(account, Listed::Folder(folder), limit)
}

/// The rows of the messages carrying one tag, in D-55's order — the list a shell draws when a
/// tag is selected (#341). `tag` is the name a gesture takes, without NFR-54's isolation.
///
/// **A tag spans folders, except the bin.** A tag says what a message is about rather than
/// where it is, so an archived message carrying it is listed; one in Trash or Spam is not,
/// for the reason a thread leaves those out ([`thread_rows`]). The overlay applies the same
/// rule (D-51): a message whose last pending placement takes it to Trash or Spam is absent at
/// once, and one being archived or moved stays, marked pending, because once that settles it
/// still carries the tag. A message whose last pending tag intent for this tag removes it is
/// absent at once. One being given the tag appears once the provider has applied it and sync
/// has recorded it, as a message moved into a folder does in [`folder_rows`].
///
/// # Errors
/// The store could not be read.
pub fn tag_rows(account: &OpenAccount, tag: &str, limit: u32) -> Result<Vec<MessageRow>, String> {
    whole(account, Listed::Tag(tag.to_owned()), limit)
}

/// One row, by identity, read exactly as the list reads it — FR-23's activation.
///
/// **Through the overlay like every other read.** A notification the user acts on after
/// archiving the message it names finds nothing here, which is the truthful answer: the list
/// no longer shows it either, and a reader opened over a row the user just put away would be
/// the one surface that disagreed.
///
/// # Errors
/// The store could not be read.
pub fn message_row(account: &OpenAccount, id: LocalId) -> Result<Option<MessageRow>, String> {
    Ok(read(
        account,
        &format!("{COLUMNS} WHERE m.id = ?1"),
        [id.to_bytes().to_vec()],
    )?
    .pop())
}

/// Whether a message is already in the state an intent asks for ([`already_holds`]), which is two
/// questions. Each is `None` where it cannot be said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AsAsked {
    /// By what Sift knows, which decides whether the change is sent: what is pending says, or the
    /// store does of a message a sync keeps current ([`Folders::keeps_state`], #498).
    pub known: Option<bool>,
    /// As a row shows it, which decides whether an undo has anything to take back: the stored
    /// state, however old, with what is pending over it (D-51).
    pub shown: Option<bool>,
}

/// Whether `message` is already in the state `intent` asks for. What keeps a gesture, and its undo,
/// to the messages it changes (FR-15, #476).
///
/// Neither is said where there is no state to ask about — an intent that moves, for which [`moved`]
/// answers, or one that destroys or reports — nor where the store has no such message or could not
/// be read, nor where the message carries a tag that may be the one named ([`same_tag`]).
///
/// Not [`message_row`], which has no answer for a message the overlay hides: one just archived is
/// still read or unread. `pending` and `folders` are the caller's to keep, as [`rows_of`]'s is.
#[must_use]
pub fn already_holds(
    account: &OpenAccount,
    pending: &mut Pending,
    folders: Option<&Folders>,
    message: LocalId,
    intent: &sift_mutations::intent::Intent,
) -> AsAsked {
    let (store, identity) = (&account.store.store, account.capabilities.tag_identity);
    let Some(wanted) = wanted(intent) else {
        return AsAsked::default();
    };
    let Some(stored) = stored_state(store, identity, message, intent) else {
        return AsAsked::default();
    };
    let pending = pending.overlay(account).for_message(message);
    let over = |state| Some(after_pending(identity, pending, intent, state)? == wanted);
    let kept = folders.is_some_and(|folders| folders.keeps_state(store, message));
    AsAsked {
        known: over(stored.filter(|_| kept)),
        shown: over(stored),
    }
}

/// Whether nothing need be sent for `message` to end as `intent` asks: the store is known to have
/// it so ([`Folders::keeps_state`]), and none of `others`, its changes the server may have taken or
/// may still be sent, asks otherwise. What lets a change and the opposite one after it cancel
/// (#483, #498, D-86).
///
/// The stored state alone, and not what is pending over it: the pending change is one of the two
/// that would go. Each of the others is asked on its own, because any of them may be refused.
pub(crate) fn nothing_to_send(
    store: &rusqlite::Connection,
    identity: TagIdentity,
    folders: Option<&Folders>,
    message: LocalId,
    intent: &sift_mutations::intent::Intent,
    others: &[&sift_mutations::intent::Intent],
) -> bool {
    let wanted = wanted(intent);
    wanted.is_some()
        && folders.is_some_and(|folders| folders.keeps_state(store, message))
        && stored_state(store, identity, message, intent) == Some(wanted)
        && others.iter().all(|other| {
            after_pending(identity, core::slice::from_ref(*other), intent, wanted) == wanted
        })
}

/// Unread, flagged or tagged, whichever `intent` is about: whether it wants that. `None` where it
/// asks for no such state.
pub(crate) const fn wanted(intent: &sift_mutations::intent::Intent) -> Option<bool> {
    use sift_mutations::intent::Intent;
    match intent {
        Intent::MarkUnread | Intent::Flag | Intent::AddTag { .. } => Some(true),
        Intent::MarkRead | Intent::Unflag | Intent::RemoveTag { .. } => Some(false),
        Intent::Archive
        | Intent::DeleteToTrash
        | Intent::PermanentlyDelete
        | Intent::MoveTo { .. }
        | Intent::ReportJunk
        | Intent::ReportNotJunk => None,
    }
}

/// The same of `message` as the store has it. `None` where the store has no such message or could
/// not be read, and `Some(None)` where it does not say.
fn stored_state(
    store: &rusqlite::Connection,
    identity: TagIdentity,
    message: LocalId,
    intent: &sift_mutations::intent::Intent,
) -> Option<Option<bool>> {
    use sift_mutations::intent::Intent;
    let flags: i64 = store
        .prepare_cached("SELECT flags FROM message WHERE id = ?1")
        .and_then(|mut stmt| stmt.query_row([message.to_bytes().to_vec()], |r| r.get(0)))
        .ok()?;
    Some(match intent {
        Intent::AddTag { name } | Intent::RemoveTag { name } => {
            tag::stored(store, identity, message, name)
        }
        Intent::Flag | Intent::Unflag => Some(sift_store::flags::is_flagged(flags)),
        _ => Some(!sift_store::flags::is_read(flags)),
    })
}

/// The same once all that is `pending` is applied to `state` (D-51).
fn after_pending(
    identity: TagIdentity,
    pending: &[sift_mutations::intent::Intent],
    intent: &sift_mutations::intent::Intent,
    state: Option<bool>,
) -> Option<bool> {
    use sift_mutations::intent::Intent;
    match intent {
        Intent::AddTag { name } | Intent::RemoveTag { name } => {
            tag::after_pending(identity, pending, name, state)
        }
        Intent::Flag | Intent::Unflag => overlay_flagged(pending).or(state),
        _ => overlay_read_state(pending).or(state),
    }
}

/// One thread's messages, oldest first, through the overlay — D-54's native rows (#199).
///
/// **Conversation order, not D-55's.** The list is newest first because the newest mail is
/// what a person is looking for; a conversation is read in the order it was written, so a
/// thread's members are listed by the same server-assigned received time ascending, with
/// identity breaking ties exactly as the list breaks them.
///
/// The thread is the one `message` belongs to (D-103's local identity), and a message that
/// belongs to none is its own thread of one. `limit` bounds what is read; the caller chooses
/// it, as an observation's window does.
///
/// **A conversation spans folders, except the bin.** A thread is the account's, not a
/// folder's (D-83 keeps a message reachable through its thread whatever folder it is in), so
/// the reply in Sent and the archived message are members wherever the thread was expanded.
/// A member in Trash or Spam is not: mail the user threw away is not part of the conversation
/// they are reading. The message the thread was expanded from is always listed, so a thread
/// expanded from the Trash still shows the message it was expanded from.
///
/// The overlay applies the same rule rather than the list's (D-51): a member whose last
/// pending intent takes it to Trash or Spam is absent at once, and one being archived or
/// moved stays, marked pending — because once that settles it is still a member, and a member
/// hidden while its change is queued and shown once it settles would contradict itself.
///
/// That holds in the other direction too (#212): a member recorded in Trash or Spam whose last
/// pending intent takes it **out** — FR-15's undo of a settled delete or a move from the Trash
/// to a folder outside the bin, an archive where it is a move, or `ReportNotJunk` for a member
/// in Spam — is listed at once, marked pending, rather than appearing only once the provider
/// has moved it. An intent that leaves the member in the bin once settled (an archive that only
/// removes the inbox, or not junk on a Trash member) does not list it.
///
/// # Errors
/// The store could not be read.
pub fn thread_rows(
    account: &OpenAccount,
    message: LocalId,
    limit: u32,
) -> Result<Vec<MessageRow>, String> {
    let member = conversation_member(account, message)?;
    read_as(
        account,
        &account.queue.overlay(),
        &format!(
            "{COLUMNS}
             WHERE m.id = ?2
                OR (m.thread_id = (SELECT s.thread_id FROM message s WHERE s.id = ?2)
                    AND {member})
             ORDER BY m.received_at_millis ASC, m.id ASC
             LIMIT ?1"
        ),
        rusqlite::params![i64::from(limit), message.to_bytes().to_vec()],
        View::Thread,
    )
}

/// Whether message `m` is recorded in a Trash or Spam folder — out of a conversation.
const IN_THE_BIN: &str = "EXISTS (SELECT 1 FROM message_location l
                                  JOIN folder f ON f.id = l.folder_id
                                  WHERE l.message_id = m.id
                                    AND f.special_use IN ('Trash', 'Spam'))";

/// The SQL predicate over `m` that admits a member of `message`'s conversation: not in the
/// bin, **or** in it with a pending intent taking it out (#212).
///
/// The stored location is the provider's last word and the overlay is the user's, so the
/// predicate cannot be [`IN_THE_BIN`] alone: that drops the member before [`read_as`] ever
/// consults the overlay. The members it rescues are found here, before the query, so that
/// `LIMIT` counts the rows the person will see rather than ones discarded after it.
///
/// The identities are written into the predicate as blob literals. They are 16 bytes each,
/// hex-encoded here from a [`LocalId`], so no text from the store or the network reaches the
/// statement.
fn conversation_member(account: &OpenAccount, message: LocalId) -> Result<String, String> {
    let overlay = account.queue.overlay();
    if overlay.is_empty() {
        return Ok(format!("NOT {IN_THE_BIN}"));
    }
    let mut stmt = account
        .store
        .store
        .prepare(&format!(
            "SELECT m.id FROM message m
             WHERE m.thread_id = (SELECT s.thread_id FROM message s WHERE s.id = ?1)
               AND {IN_THE_BIN}"
        ))
        .map_err(|e| e.to_string())?;
    let binned = stmt
        .query_map([message.to_bytes().to_vec()], |r| r.get::<_, Vec<u8>>(0))
        .map_err(|e| e.to_string())?;
    let mut rescued = Vec::new();
    for key in binned {
        let key = key.map_err(|e| e.to_string())?;
        let bytes: [u8; 16] = key
            .as_slice()
            .try_into()
            .map_err(|_| "identity is not 16 bytes")?;
        let pending = overlay.for_message(LocalId::from_bytes(bytes));
        if last_placement(pending).is_some_and(|last| leaves_the_bin(last, account, &key)) {
            let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
            rescued.push(format!("X'{hex}'"));
        }
    }
    Ok(if rescued.is_empty() {
        format!("NOT {IN_THE_BIN}")
    } else {
        format!("(NOT {IN_THE_BIN} OR m.id IN ({}))", rescued.join(", "))
    })
}

/// The last pending intent that decides where a message will be — D-51's "the last intent
/// decides" — for the list view and the thread's folder rule.
///
/// Every intent that moves a message counts, `ReportNotJunk` included: it takes a message out
/// of Spam, and is FR-15's compensation for `ReportJunk`, so a junk report followed by its
/// undo nets to the message staying where it was.
fn last_placement(
    pending: &[sift_mutations::intent::Intent],
) -> Option<&sift_mutations::intent::Intent> {
    use sift_mutations::intent::Intent;
    pending.iter().rev().find(|i| {
        i.removes_from_view() || matches!(i, Intent::MoveTo { .. } | Intent::ReportNotJunk)
    })
}

/// Whether `message` stands for a conversation — a thread holding more than itself.
///
/// What scopes D-54's two thread gestures: expanding a message that is its own thread would
/// list the row already on screen and nothing else. Counted from the store, with
/// [`thread_rows`]'s folder rule — the same predicate, so a member in Trash or Spam being moved
/// out counts as company here exactly as it is listed there (#212) — so a message whose only
/// company is in Trash or Spam is not offered a thread that would show it alone.
///
/// # Errors
/// The store could not be read.
pub fn is_thread(account: &OpenAccount, message: LocalId) -> Result<bool, String> {
    let member = conversation_member(account, message)?;
    account
        .store
        .store
        .query_row(
            &format!(
                "SELECT COUNT(*) > 0 FROM message m
                 WHERE m.id <> ?1
                   AND m.thread_id = (SELECT s.thread_id FROM message s WHERE s.id = ?1)
                   AND {member}"
            ),
            [message.to_bytes().to_vec()],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
}

/// What a row is made of — one projection, so the list and a single row cannot drift apart.
const COLUMNS: &str = "SELECT m.id, m.received_at_millis, m.origination_millis, m.sender,
        m.subject, m.snippet, m.flags, m.has_attachments, m.fallback_digest,
        (SELECT COUNT(*) FROM message t WHERE t.thread_id = m.thread_id)
     FROM message m";

/// Which surface a read is for, which decides what a pending intent hides.
#[derive(Clone, Copy)]
enum View {
    /// FR-6's list: anything that leaves the view is gone.
    List,
    /// D-54's thread rows: only what leaves the conversation is gone.
    Thread,
}

fn read<P: rusqlite::Params>(
    account: &OpenAccount,
    sql: &str,
    params: P,
) -> Result<Vec<MessageRow>, String> {
    read_as(account, &account.queue.overlay(), sql, params, View::List)
}

fn read_as<P: rusqlite::Params>(
    account: &OpenAccount,
    overlay: &Overlay,
    sql: &str,
    params: P,
    view: View,
) -> Result<Vec<MessageRow>, String> {
    let mut stmt = account
        .store
        .store
        .prepare(sql)
        .map_err(|e| e.to_string())?;

    let raw = stmt
        .query_map(params, |r| {
            let key: Vec<u8> = r.get(0)?;
            let received: i64 = r.get(1)?;
            let origination: Option<i64> = r.get(2)?;
            let sender: String = r.get(3)?;
            let subject: Option<String> = r.get(4)?;
            let snippet: Option<String> = r.get(5)?;
            let flags: i64 = r.get(6)?;
            let attachments: i64 = r.get(7)?;
            let digest: Vec<u8> = r.get(8)?;
            let thread_count: i64 = r.get(9)?;
            Ok((
                key,
                received,
                origination,
                sender,
                subject,
                snippet,
                flags,
                attachments,
                digest,
                thread_count,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for row in raw {
        let (
            key,
            received,
            origination,
            sender,
            subject,
            snippet,
            flags,
            attachments,
            digest,
            threads,
        ) = row.map_err(|e| e.to_string())?;
        let id = identity(&key)?;

        // D-51. The overlay is consulted before anything is formatted, because a row it
        // removes is not a row a shell should be told about at all.
        //
        // **The last intent decides, not any of them.** `any(removes_from_view)` reads as the
        // safe answer and is not: an archive followed by FR-15's compensation is a sequence
        // whose net effect is nothing, and under `any` the row stayed hidden — so undo put the
        // message back and the user watched it not come back. The overlay is ordered, and the
        // last thing that happened is what is true.
        //
        // Both views select with [`last_placement`], so a junk report followed by its undo
        // (`ReportNotJunk`, which `removes` does not count as a removal) shows the row again
        // while the undo is queued (#214), as an archive followed by its compensation does.
        let pending = overlay.for_message(id);
        let hidden = match view {
            View::List => last_placement(pending).is_some_and(|last| removes(last, account, id)),
            // The same selection [`conversation_member`] rescued the row with, so the two
            // cannot disagree about a member leaving the bin.
            View::Thread => {
                last_placement(pending).is_some_and(|last| leaves_conversation(last, account))
            }
        };
        if hidden {
            continue;
        }

        let base_unread = !sift_store::flags::is_read(flags);
        let base_flagged = sift_store::flags::is_flagged(flags);
        out.push(MessageRow {
            id,
            account: account.id,
            received_millis: u64::try_from(received).unwrap_or(0),
            origination_millis: origination.and_then(|o| u64::try_from(o).ok()).unwrap_or(0),
            sender,
            subject: subject.unwrap_or_default(),
            snippet: snippet.unwrap_or_default(),
            // The overlay decides read and flagged state where it holds an opinion, because
            // the base row is the server's and the overlay is the user's.
            unread: overlay_read_state(pending).unwrap_or(base_unread),
            flagged: overlay_flagged(pending).unwrap_or(base_flagged),
            has_attachments: attachments != 0,
            digest: digest_of(&digest),
            thread_count: u32::try_from(threads).unwrap_or(1),
            // What has not been applied yet: an applied intent still overlays the row until its
            // delta is walked (#329), and is no longer pending.
            pending: overlay
                .unsettled(id)
                .iter()
                .map(sift_mutations::intent::Intent::name)
                .collect(),
            corrected: account.corrected.contains(&id),
        });
    }
    Ok(out)
}

impl crate::App {
    /// The reader has rendered `message`, so the person has looked at it: its D-38 correction
    /// mark goes (#334). Whether one went, so the caller knows the list has a row to redraw.
    pub fn corrected_seen(&mut self, message: LocalId) -> bool {
        self.accounts
            .values_mut()
            .any(|account| account.corrected.remove(&message))
    }
}

impl OpenAccount {
    /// Drop the D-38 correction marks of messages the store no longer holds (#334).
    ///
    /// A refused message the server later expunged — WRITE-4's delete-forever — is never
    /// rendered or acted on again, so neither [`crate::App::corrected_seen`] nor an enqueued
    /// intent would ever clear its mark. Run after a sync walk, which is what removes rows. A
    /// store that cannot be read keeps the mark: a row shown marked is the safe side.
    pub(crate) fn prune_corrected(&mut self) {
        if self.corrected.is_empty() {
            return;
        }
        let store = &self.store.store;
        self.corrected.retain(|id| {
            !matches!(
                store.query_row(
                    "SELECT 1 FROM message WHERE id = ?1",
                    rusqlite::params![id.to_bytes().to_vec()],
                    |_| Ok(()),
                ),
                Err(rusqlite::Error::QueryReturnedNoRows)
            )
        });
    }
}

/// The unread state a pending intent asserts, where one does.
///
/// The **last** such intent wins, because that is the order they will reach the server in and
/// the overlay's whole job is to show what the user will end up with.
pub(crate) fn overlay_read_state(pending: &[sift_mutations::intent::Intent]) -> Option<bool> {
    use sift_mutations::intent::Intent;
    pending.iter().rev().find_map(|i| match i {
        Intent::MarkRead => Some(false),
        Intent::MarkUnread => Some(true),
        _ => None,
    })
}

/// The flag state a pending intent asserts, where one does.
fn overlay_flagged(pending: &[sift_mutations::intent::Intent]) -> Option<bool> {
    use sift_mutations::intent::Intent;
    pending.iter().rev().find_map(|i| match i {
        Intent::Flag => Some(true),
        Intent::Unflag => Some(false),
        _ => None,
    })
}

/// The first eight bytes of D-44's digest, which is what a display-time comparison needs.
fn digest_of(bytes: &[u8]) -> u64 {
    let mut head = [0u8; 8];
    let take = bytes.len().min(8);
    head[..take].copy_from_slice(&bytes[..take]);
    u64::from_be_bytes(head)
}

/// Whether one pending intent takes the message out of the view.
///
/// Every removing intent does, with one exception that matters: a `MoveTo` whose destination is
/// a folder the message is **already recorded in** is a message being put back where it was,
/// which is what FR-15's compensation for an archive looks like. Treating that as a removal is
/// what made an undone archive invisible.
fn removes(
    intent: &sift_mutations::intent::Intent,
    account: &OpenAccount,
    message: LocalId,
) -> bool {
    if let sift_mutations::intent::Intent::MoveTo { folder } = intent {
        let already_there: bool = account
            .store
            .store
            .query_row(
                "SELECT 1 FROM message_location WHERE message_id = ?1 AND folder_id = ?2",
                rusqlite::params![message.to_bytes().to_vec(), folder],
                |_| Ok(true),
            )
            .unwrap_or(false);
        return !already_there;
    }
    intent.removes_from_view()
}

/// Whether one pending intent takes the message out of its conversation: into Trash or Spam.
///
/// [`thread_rows`]'s folder rule, applied before the provider has. An archive or a move to
/// any other folder leaves the message a member, so it does not hide it.
fn leaves_conversation(intent: &sift_mutations::intent::Intent, account: &OpenAccount) -> bool {
    use sift_mutations::intent::Intent;
    match intent {
        Intent::DeleteToTrash | Intent::ReportJunk => true,
        Intent::MoveTo { folder } => account
            .store
            .store
            .query_row(
                "SELECT 1 FROM folder WHERE id = ?1 AND special_use IN ('Trash', 'Spam')",
                [folder],
                |_| Ok(true),
            )
            .unwrap_or(false),
        _ => false,
    }
}

/// Whether one pending intent takes a member recorded in Trash or Spam out of it on **every**
/// account that declares what this one does — the rescue [`conversation_member`] makes.
///
/// Only intents that leave the bin once they settle rescue a member, or it is listed while
/// queued and hidden once settled: the reverse of the contradiction #212 removed.
///
/// - A move to a folder that is not Trash or Spam lands the message there and nowhere in the
///   bin, on a provider whose locations are labels as on one whose locations are folders.
/// - An archive leaves the bin only where it is a move, `ArchiveSemantics::MoveToSpecialUse`.
///   `RemoveFromInbox` takes away the inbox and nothing else, so a binned member stays binned.
/// - Not junk is certain to take a message out of Spam, and is not a way out of the Trash: a
///   provider may lift only the junk location, so a member recorded in the Trash is not
///   rescued by it.
///
/// `message` is the member's identity as stored.
fn leaves_the_bin(
    intent: &sift_mutations::intent::Intent,
    account: &OpenAccount,
    message: &[u8],
) -> bool {
    use sift_mutations::intent::Intent;
    match intent {
        Intent::MoveTo { .. } => !leaves_conversation(intent, account),
        Intent::Archive => account.capabilities.archive == ArchiveSemantics::MoveToSpecialUse,
        Intent::ReportNotJunk => !account
            .store
            .store
            .query_row(
                "SELECT 1 FROM message_location l JOIN folder f ON f.id = l.folder_id
                 WHERE l.message_id = ?1 AND f.special_use = 'Trash'",
                [message],
                |_| Ok(true),
            )
            .unwrap_or(false),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
