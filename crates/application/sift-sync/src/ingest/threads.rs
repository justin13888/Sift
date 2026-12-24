//! D-103: which thread an envelope places its message in, and what a held message leaves.

use super::*;

/// D-103: a thread has local identity, assigned at creation.
///
/// Where the provider offers a conversation identifier, FR-11 prefers it — so a message
/// whose conversation is already known joins the existing thread, and the identity that
/// survives is the one that was there. Threads never split.
///
/// `current` is the thread a held message is in now, `None` for a message not yet held or
/// held only as a presence.
///
/// - **No conversation.** A held message stays where it is: an envelope that names no
///   conversation is no evidence against the one the message was placed in, and moving it out
///   would split that thread. A message with no thread yet is a thread of its own, and that
///   thread is a row like any other (#356): the message's foreign key needs it, and the
///   eviction pass retires it with its last message. Its identity is the message's own, which
///   D-78 never reuses, so no later message can collide with it.
/// - **A conversation somebody holds.** A message not in any thread joins it. A held message
///   whose thread has no conversation of its own, or holds no other message, is the link
///   between two threads, and they **merge** with the older identity surviving. A held
///   message whose thread is another conversation still shared by other messages is the
///   provider moving it, and it joins the conversation the provider names (FR-11).
/// - **A conversation nobody holds.** A held message whose thread the same rule would merge
///   names that thread with the conversation — the same thread, now recorded. One moved out of
///   a conversation others still share gets a new thread under a new identity, since its own
///   may already name the thread it is leaving. A message not in any thread starts one under
///   its own identity.
pub(super) fn place(
    tx: &Transaction<'_>,
    envelope: &Envelope,
    message: LocalId,
    current: Option<LocalId>,
    ids: &LocalIdGenerator,
) -> Result<LocalId, IngestError> {
    let received = i64::try_from(envelope.received_at_millis).unwrap_or(i64::MAX);
    let subject = envelope
        .subject
        .as_deref()
        .map(|s| normalize::for_index(s).as_str().to_owned());
    let Some(remote) = envelope.thread_id.as_deref() else {
        if let Some(current) = current {
            touch(tx, current, received)?;
            return Ok(current);
        }
        create(tx, message, None, subject.as_deref(), received)?;
        return Ok(message);
    };
    let named: Option<LocalId> = tx
        .query_row(
            "SELECT id FROM thread WHERE remote_thread_id = ?1",
            params![remote],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?
        .map(|bytes| identity(&bytes));
    let merges = match current {
        Some(current) if Some(current) != named => mergeable(tx, current, message)?,
        _ => false,
    };
    match (named, current) {
        (Some(named), Some(current)) if merges => merge(tx, current, named, remote, received),
        (Some(named), _) => {
            // D-102 counts the messages a thread holds, so only a message new to it adds one:
            // a held message seen again in the thread it is already in — a flag change, a
            // search hit, a refetch — is already counted (#362). The thread a moved message
            // left gives its one back in `leave`.
            let joins = i64::from(current != Some(named));
            tx.execute(
                "UPDATE thread SET
                    last_activity_millis = max(last_activity_millis, ?2),
                    message_count = message_count + ?3
                 WHERE id = ?1",
                params![named.to_bytes().to_vec(), received, joins],
            )?;
            Ok(named)
        }
        (None, Some(current)) if merges => {
            tx.execute(
                "UPDATE thread SET remote_thread_id = ?2,
                    last_activity_millis = max(last_activity_millis, ?3)
                 WHERE id = ?1",
                params![current.to_bytes().to_vec(), remote, received],
            )?;
            Ok(current)
        }
        (None, Some(_)) => {
            let id = ids.next();
            create(tx, id, Some(remote), subject.as_deref(), received)?;
            Ok(id)
        }
        (None, None) => {
            create(tx, message, Some(remote), subject.as_deref(), received)?;
            Ok(message)
        }
    }
}

/// A held message has moved from `left` to `joined`: the thread it left holds one message
/// fewer. Only a thread that still holds others is ever left this way — one it alone was in
/// merges instead — so the row stays. A merge retired the thread it left already, and this
/// finds nothing to change.
pub(super) fn leave(
    tx: &Transaction<'_>,
    left: Option<LocalId>,
    joined: LocalId,
) -> Result<(), IngestError> {
    if let Some(left) = left.filter(|left| *left != joined) {
        tx.execute(
            "UPDATE thread SET message_count = max(message_count - 1, 1) WHERE id = ?1",
            params![left.to_bytes().to_vec()],
        )?;
    }
    Ok(())
}

pub(super) fn identity(bytes: &[u8]) -> LocalId {
    let key: [u8; 16] = bytes.try_into().unwrap_or([0; 16]);
    LocalId::from_bytes(key)
}

fn create(
    tx: &Transaction<'_>,
    id: LocalId,
    remote: Option<&str>,
    subject: Option<&str>,
    received: i64,
) -> Result<(), IngestError> {
    tx.execute(
        "INSERT INTO thread (id, remote_thread_id, normalized_subject,
                             last_activity_millis, message_count)
         VALUES (?1, ?2, ?3, ?4, 1)",
        params![id.to_bytes().to_vec(), remote, subject, received],
    )?;
    Ok(())
}

fn touch(tx: &Transaction<'_>, thread: LocalId, received: i64) -> Result<(), IngestError> {
    tx.execute(
        "UPDATE thread SET last_activity_millis = max(last_activity_millis, ?2) WHERE id = ?1",
        params![thread.to_bytes().to_vec(), received],
    )?;
    Ok(())
}

/// Whether `thread` is the message's own to carry into a conversation: it names none — a
/// thread-less message's row, or one reconstruction built — or it holds no other message.
fn mergeable(tx: &Transaction<'_>, thread: LocalId, message: LocalId) -> Result<bool, IngestError> {
    Ok(tx.query_row(
        "SELECT t.remote_thread_id IS NULL
             OR NOT EXISTS (SELECT 1 FROM message WHERE thread_id = t.id AND id != ?2)
         FROM thread t WHERE t.id = ?1",
        params![thread.to_bytes().to_vec(), message.to_bytes().to_vec()],
        |r| r.get(0),
    )?)
}

/// D-103's merge: the older identity survives — under D-78's time-ordered identities, the
/// lesser — takes the retired thread's messages and the conversation, and counts both.
fn merge(
    tx: &Transaction<'_>,
    a: LocalId,
    b: LocalId,
    remote: &str,
    received: i64,
) -> Result<LocalId, IngestError> {
    let (survivor, retired) = if a < b { (a, b) } else { (b, a) };
    let (survivor_key, retired_key) = (survivor.to_bytes().to_vec(), retired.to_bytes().to_vec());
    let (held, activity): (i64, i64) = tx.query_row(
        "SELECT message_count, last_activity_millis FROM thread WHERE id = ?1",
        params![retired_key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    tx.execute(
        "UPDATE message SET thread_id = ?1 WHERE thread_id = ?2",
        params![survivor_key, retired_key],
    )?;
    tx.execute("DELETE FROM thread WHERE id = ?1", params![retired_key])?;
    tx.execute(
        "UPDATE thread SET remote_thread_id = ?2,
            message_count = message_count + ?3,
            last_activity_millis = max(last_activity_millis, ?4, ?5)
         WHERE id = ?1",
        params![survivor_key, remote, held, activity, received],
    )?;
    Ok(survivor)
}
