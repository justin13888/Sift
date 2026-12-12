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
use sift_provider::capability::ArchiveSemantics;

use crate::OpenAccount;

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
    /// The intents standing against this row that have not settled — D-51's overlay, named
    /// so a shell can say *why* a row looks the way it does.
    pub pending: Vec<&'static str>,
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
    read(
        account,
        &format!(
            "{COLUMNS}
             ORDER BY m.received_at_millis DESC, m.id DESC
             LIMIT ?1"
        ),
        [i64::from(limit)],
    )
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
    read(
        account,
        &format!(
            "{COLUMNS}
             WHERE EXISTS (SELECT 1 FROM message_location l
                           WHERE l.message_id = m.id AND l.folder_id = ?2)
             ORDER BY m.received_at_millis DESC, m.id DESC
             LIMIT ?1"
        ),
        rusqlite::params![i64::from(limit), folder],
    )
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
    read_as(account, sql, params, View::List)
}

fn read_as<P: rusqlite::Params>(
    account: &OpenAccount,
    sql: &str,
    params: P,
    view: View,
) -> Result<Vec<MessageRow>, String> {
    let overlay: Overlay = account.queue.overlay();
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
        let bytes: [u8; 16] = key.try_into().map_err(|_| "identity is not 16 bytes")?;
        let id = LocalId::from_bytes(bytes);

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
            pending: pending
                .iter()
                .map(sift_mutations::intent::Intent::name)
                .collect(),
        });
    }
    Ok(out)
}

/// The unread state a pending intent asserts, where one does.
///
/// The **last** such intent wins, because that is the order they will reach the server in and
/// the overlay's whole job is to show what the user will end up with.
fn overlay_read_state(pending: &[sift_mutations::intent::Intent]) -> Option<bool> {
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
mod tests {
    use super::*;
    use crate::App;

    #[test]
    fn a_folder_lists_only_what_the_store_records_in_it() {
        let mut app = App::new();
        app.add_account("mail", "rich").expect("add");
        let account = app.account("mail").expect("open");
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (2, 'work', NULL, 'Work', 1)",
                [],
            )
            .expect("folder");
        let inbox = LocalId::from_u128(1);
        let work = LocalId::from_u128(2);
        crate::insert_message(account, inbox, "in the inbox", 100).expect("insert");
        crate::insert_message(account, work, "filed under work", 200).expect("insert");
        account
            .store
            .store
            .execute(
                "UPDATE message_location SET folder_id = 2 WHERE message_id = ?1",
                rusqlite::params![work.to_bytes().to_vec()],
            )
            .expect("move");

        let account = app.account("mail").expect("open");
        let subjects = |folder| -> Vec<String> {
            folder_rows(account, folder, 50)
                .expect("rows")
                .into_iter()
                .map(|r| r.subject)
                .collect()
        };
        assert_eq!(subjects(1), ["in the inbox"]);
        assert_eq!(subjects(2), ["filed under work"]);
        assert!(subjects(99).is_empty(), "a folder nobody has holds nothing");
        // The account's own list is still every message, newest first.
        assert_eq!(message_rows(account, 50).expect("rows").len(), 2);
    }

    #[test]
    fn a_junk_report_being_undone_shows_the_row_again_in_the_list() {
        use sift_mutations::intent::Intent;
        let mut app = App::new();
        app.add_account("mail", "rich").expect("add");
        let account = app.account("mail").expect("open");
        let id = LocalId::from_u128(1);
        crate::insert_message(account, id, "reported", 100).expect("insert");
        let listed = |account: &OpenAccount| -> Vec<LocalId> {
            message_rows(account, 50)
                .expect("rows")
                .into_iter()
                .map(|r| r.id)
                .collect()
        };

        account.queue.enqueue(1, id, Intent::ReportJunk, 0);
        assert!(listed(account).is_empty(), "a junk report hides the row");
        // FR-15's compensation, queued behind the report: the last intent decides (#214).
        account.queue.enqueue(2, id, Intent::ReportNotJunk, 1);
        assert_eq!(listed(account), [id]);
    }

    /// Three messages, two of them one conversation, and the store said so.
    fn threaded(app: &mut App) -> (LocalId, LocalId, LocalId) {
        app.add_account("mail", "rich").expect("add");
        let account = app.account("mail").expect("open");
        let (first, reply, alone) = (
            LocalId::from_u128(1),
            LocalId::from_u128(2),
            LocalId::from_u128(3),
        );
        crate::insert_message(account, first, "lunch?", 100).expect("insert");
        crate::insert_message(account, reply, "re: lunch?", 300).expect("insert");
        crate::insert_message(account, alone, "invoice", 200).expect("insert");
        let thread = LocalId::from_u128(99).to_bytes().to_vec();
        account
            .store
            .store
            .execute(
                "INSERT INTO thread (id, last_activity_millis, message_count)
                 VALUES (?1, 300, 2)",
                [&thread],
            )
            .expect("thread");
        for member in [first, reply] {
            account
                .store
                .store
                .execute(
                    "UPDATE message SET thread_id = ?1 WHERE id = ?2",
                    rusqlite::params![&thread, member.to_bytes().to_vec()],
                )
                .expect("join");
        }
        (first, reply, alone)
    }

    #[test]
    fn a_thread_lists_its_members_oldest_first_from_any_of_them() {
        // D-54's rows: the conversation in the order it was written, whichever member the
        // person expanded it from.
        let mut app = App::new();
        let (first, reply, alone) = threaded(&mut app);
        let account = app.account("mail").expect("open");
        for from in [first, reply] {
            let ids: Vec<LocalId> = thread_rows(account, from, 50)
                .expect("rows")
                .into_iter()
                .map(|r| r.id)
                .collect();
            assert_eq!(ids, [first, reply]);
        }
        // A message that belongs to no other is its own thread of one, not an empty one.
        let ids: Vec<LocalId> = thread_rows(account, alone, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [alone]);
        // And the bound is honoured.
        assert_eq!(thread_rows(account, first, 1).expect("rows").len(), 1);
        // A message nobody holds has no thread to list.
        assert!(
            thread_rows(account, LocalId::from_u128(42), 50)
                .expect("rows")
                .is_empty()
        );
    }

    #[test]
    fn only_a_message_with_company_is_a_thread() {
        let mut app = App::new();
        let (first, reply, alone) = threaded(&mut app);
        let account = app.account("mail").expect("open");
        assert!(is_thread(account, first).expect("read"));
        assert!(is_thread(account, reply).expect("read"));
        assert!(!is_thread(account, alone).expect("read"), "a thread of one");
        assert!(!is_thread(account, LocalId::from_u128(42)).expect("read"));
    }

    #[test]
    fn a_member_being_archived_stays_and_one_being_binned_goes() {
        // D-51 with the thread's rule: an archived member is still a member once it settles,
        // so it is not hidden while it is queued; one going to the Trash leaves at once.
        use sift_mutations::intent::Intent;
        let mut app = App::new();
        let (first, reply, _) = threaded(&mut app);
        let account = app.account("mail").expect("open");
        account.queue.enqueue(1, first, Intent::Archive, 0);
        let rows = thread_rows(account, reply, 50).expect("rows");
        assert_eq!(
            rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            [first, reply]
        );
        assert_eq!(rows[0].pending, ["archive"], "listed, and marked pending");
        account.queue.enqueue(2, first, Intent::DeleteToTrash, 1);
        let ids: Vec<LocalId> = thread_rows(account, reply, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [reply]);
    }

    #[test]
    fn a_member_in_the_bin_is_not_part_of_the_conversation() {
        let mut app = App::new();
        let (first, reply, _) = threaded(&mut app);
        let account = app.account("mail").expect("open");
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (3, 'bin', 'Trash', 'Trash', 1)",
                [],
            )
            .expect("folder");
        account
            .store
            .store
            .execute(
                "UPDATE message_location SET folder_id = 3 WHERE message_id = ?1",
                rusqlite::params![first.to_bytes().to_vec()],
            )
            .expect("bin");
        let ids = |from| -> Vec<LocalId> {
            thread_rows(account, from, 50)
                .expect("rows")
                .into_iter()
                .map(|r| r.id)
                .collect()
        };
        assert_eq!(ids(reply), [reply], "the binned message is left out");
        assert_eq!(
            ids(first),
            [first, reply],
            "except where it was expanded from"
        );
        assert!(
            !is_thread(account, reply).expect("read"),
            "no thread whose only company is in the bin"
        );
        assert!(is_thread(account, first).expect("read"));
    }

    /// `threaded`, with `first` recorded in a bin folder of `special_use`.
    fn binned(app: &mut App, special_use: &str) -> (LocalId, LocalId) {
        let (first, reply, _) = threaded(app);
        let account = app.account("mail").expect("open");
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (3, 'bin', ?1, 'Bin', 1)",
                [special_use],
            )
            .expect("folder");
        account
            .store
            .store
            .execute(
                "UPDATE message_location SET folder_id = 3 WHERE message_id = ?1",
                rusqlite::params![first.to_bytes().to_vec()],
            )
            .expect("bin");
        (first, reply)
    }

    #[test]
    fn a_member_being_taken_out_of_the_bin_is_listed_while_it_is_queued() {
        // #212: the converse of an archived member staying. A member in the Trash being moved
        // back is a member once that settles, so it is listed now, marked pending — and
        // `is_thread` agrees that it is company.
        use sift_mutations::intent::Intent;
        let mut app = App::new();
        let (first, reply) = binned(&mut app, "Trash");
        let account = app.account("mail").expect("open");
        assert!(!is_thread(account, reply).expect("read"));
        account
            .queue
            .enqueue(1, first, Intent::MoveTo { folder: 1 }, 0);
        let rows = thread_rows(account, reply, 50).expect("rows");
        assert_eq!(
            rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            [first, reply]
        );
        assert_eq!(rows[0].pending, ["move-to"], "listed, and marked pending");
        assert!(is_thread(account, reply).expect("read"));
        // The last intent decides: sent back to the Trash, it is out again, in both.
        account.queue.enqueue(2, first, Intent::DeleteToTrash, 1);
        let ids: Vec<LocalId> = thread_rows(account, reply, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [reply]);
        assert!(!is_thread(account, reply).expect("read"));
    }

    #[test]
    fn a_member_reported_not_junk_is_listed_and_one_moved_within_the_bin_is_not() {
        use sift_mutations::intent::Intent;
        let mut app = App::new();
        let (first, reply) = binned(&mut app, "Spam");
        let account = app.account("mail").expect("open");
        // A move from Spam to Spam is not out of the bin.
        account
            .queue
            .enqueue(1, first, Intent::MoveTo { folder: 3 }, 0);
        assert_eq!(thread_rows(account, reply, 50).expect("rows").len(), 1);
        assert!(!is_thread(account, reply).expect("read"));
        // Not junk takes it out of Spam, and is the last word over the move before it.
        account.queue.enqueue(2, first, Intent::ReportNotJunk, 1);
        let ids: Vec<LocalId> = thread_rows(account, reply, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [first, reply]);
        assert!(is_thread(account, reply).expect("read"));
        // A rescued member still counts against the bound, before the rows it displaces.
        assert_eq!(
            thread_rows(account, reply, 1)
                .expect("rows")
                .into_iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            [first]
        );
    }

    #[test]
    fn an_intent_that_leaves_a_member_in_the_bin_does_not_list_it() {
        // An archive that only removes the inbox, and not junk on a Trash member, leave the
        // member in the bin once they settle — so it is not listed while they are queued.
        use sift_mutations::intent::Intent;
        for (bin, intent) in [
            ("Trash", Intent::Archive),
            ("Spam", Intent::Archive),
            ("Trash", Intent::ReportNotJunk),
        ] {
            let mut app = App::new();
            let (first, reply) = binned(&mut app, bin);
            let account = app.account("mail").expect("open");
            account.queue.enqueue(1, first, intent.clone(), 0);
            let ids: Vec<LocalId> = thread_rows(account, reply, 50)
                .expect("rows")
                .into_iter()
                .map(|r| r.id)
                .collect();
            assert_eq!(ids, [reply], "{intent:?} from {bin}");
            assert!(!is_thread(account, reply).expect("read"), "{intent:?}");
        }
    }

    #[test]
    fn an_archive_that_is_a_move_takes_a_member_out_of_the_bin() {
        use sift_mutations::intent::Intent;
        let mut app = App::new();
        let (first, reply) = binned(&mut app, "Trash");
        let account = app.account("mail").expect("open");
        account.capabilities.archive = ArchiveSemantics::MoveToSpecialUse;
        account.queue.enqueue(1, first, Intent::Archive, 0);
        let rows = thread_rows(account, reply, 50).expect("rows");
        assert_eq!(
            rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            [first, reply]
        );
        assert_eq!(rows[0].pending, ["archive"]);
        assert!(is_thread(account, reply).expect("read"));
    }
}
