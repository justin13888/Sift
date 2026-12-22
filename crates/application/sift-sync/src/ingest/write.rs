//! The rows a page, a search or a folder's state writes.

use super::*;

/// Ingest the envelopes a server-side search found — FR-21 — and say which local identity
/// each one has.
///
/// **No cursor moves.** A search is not a delta: it says a message exists and matches, never
/// what changed, so it writes rows and nothing about any folder's position. A message already
/// held is refreshed from its envelope and keeps its identity and its provenance; one not held
/// is inserted as **discovered**, never delivered — FR-23's new mail is decided by a delta and
/// only by one, and a search finding a year-old message is not an arrival.
///
/// A message lands in every folder its envelope names that this account knows. One naming none
/// it knows — a folder the enumeration has not reached — is still inserted, with no location,
/// because the person searched for it and must be able to open it; the delta that reaches the
/// folder gives it one. Everything is one transaction, so a failed search leaves nothing
/// half-written.
///
/// # Errors
/// See [`IngestError`].
pub fn ingest_found(
    store: &mut Connection,
    envelopes: &[Envelope],
    ids: &LocalIdGenerator,
) -> Result<Vec<(RemoteMessageId, LocalId)>, IngestError> {
    let tx = store.transaction()?;
    let found = found_within(&tx, envelopes, ids)?;
    tx.commit()?;
    Ok(found)
}

/// Every message held in no location, by remote identifier, in identity order — D-129's
/// re-check reads this.
///
/// The row here is a server-search hit in no folder this account enumerates — every archived
/// Gmail message is one, because it carries no location label and so no delta ever names it,
/// and nothing else removes it. A message of a folder D-83 retired is not here: it keeps its
/// location in the retired folder, and D-83 leaves it to NFR-52's budget rather than to a
/// special path. A departure [`MoveWindow`] holds has no remote identifier and is
/// [`settle_moves`]'s, so it is not listed either.
///
/// # Errors
/// See [`IngestError`].
pub fn locationless(store: &Connection) -> Result<Vec<RemoteMessageId>, IngestError> {
    let mut stmt = store.prepare(
        "SELECT m.remote_id FROM message m
         WHERE m.remote_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM message_location l WHERE l.message_id = m.id)
         ORDER BY m.id",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows
        .map(|r| r.map(RemoteMessageId))
        .collect::<Result<_, _>>()?)
}

/// Settle one batch of D-129's re-check: `asked` is what the provider was asked for, and
/// `answered` the envelopes its successful answer carried.
///
/// What it answered is refreshed exactly as a search refreshes it, so one that now names a
/// folder this account knows lands there. What it did not answer is deleted — and its
/// full-text entries with it, by the store's own delete trigger, so local search stops finding
/// it too. A row that gained a location since it was listed, because a delta reached it in the
/// meantime, is the delta's and is not deleted. Neither is one in `spared` — D-102's set, a
/// message a queued intent names or a reader holds open — because the provider's silence is
/// weaker evidence than a delta's, and deleting a row an intent targets would leave that intent
/// unresolvable at every flush. One transaction. Returns how many were deleted.
///
/// # Errors
/// See [`IngestError`].
pub fn reconcile_locationless(
    store: &mut Connection,
    asked: &[RemoteMessageId],
    answered: &[Envelope],
    spared: &[LocalId],
    ids: &LocalIdGenerator,
) -> Result<usize, IngestError> {
    let tx = store.transaction()?;
    found_within(&tx, answered, ids)?;
    let mut removed = 0;
    for remote in asked {
        if answered.iter().any(|e| e.id == *remote) {
            continue;
        }
        // Every unplaced row the identifier names, not the first: the index on it is not
        // unique, and sparing one must not shield another.
        let unplaced: Vec<Vec<u8>> = tx
            .prepare(
                "SELECT id FROM message m WHERE m.remote_id = ?1
                   AND NOT EXISTS (SELECT 1 FROM message_location l WHERE l.message_id = m.id)",
            )?
            .query_map(params![remote.0], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for key in unplaced {
            if spared
                .iter()
                .any(|s| s.to_bytes().as_slice() == key.as_slice())
            {
                continue;
            }
            removed += tx.execute("DELETE FROM message WHERE id = ?1", params![key])?;
        }
    }
    tx.commit()?;
    Ok(removed)
}

/// [`ingest_found`]'s rows, written inside a transaction the caller commits.
fn found_within(
    tx: &Transaction<'_>,
    envelopes: &[Envelope],
    ids: &LocalIdGenerator,
) -> Result<Vec<(RemoteMessageId, LocalId)>, IngestError> {
    let mut found = Vec::with_capacity(envelopes.len());
    for envelope in envelopes {
        let folders: Vec<i64> = envelope
            .folders
            .iter()
            .filter_map(|remote| folder_local_id(tx, remote).ok())
            .collect();
        let (first, rest) = match folders.split_first() {
            Some((first, rest)) => (Some(*first), rest),
            None => (None, &[][..]),
        };
        let local = match upsert(
            tx,
            first,
            &envelope.id,
            Some(envelope),
            Provenance::Discovered,
            ids,
        )? {
            Upsert::Inserted(local) => local,
            Upsert::Updated => tx.query_row(
                "SELECT id FROM message WHERE remote_id = ?1",
                params![envelope.id.0],
                |r| {
                    let bytes: Vec<u8> = r.get(0)?;
                    Ok(LocalId::from_bytes(
                        bytes.as_slice().try_into().unwrap_or([0; 16]),
                    ))
                },
            )?,
        };
        for folder in rest {
            tx.execute(
                "INSERT OR IGNORE INTO message_location (message_id, folder_id) VALUES (?1, ?2)",
                params![local.to_bytes().to_vec(), folder],
            )?;
        }
        found.push((envelope.id.clone(), local));
    }
    Ok(found)
}

/// Record that a folder's cursor was refused, without touching the cursor itself.
///
/// D-82 puts the folder into `Invalidated`, which is **not a resting state**: NFR-18 forbids
/// requiring the user to ask, so recovery follows immediately. The stale cursor is left in
/// place rather than cleared, because a recovery that is itself interrupted must still be
/// able to say what it was recovering from.
///
/// # Errors
/// See [`IngestError`].
pub fn mark_invalidated(store: &Connection, folder: i64) -> Result<(), IngestError> {
    store.execute(
        "INSERT INTO folder_sync_state (folder_id, state) VALUES (?1, 'Invalidated')
         ON CONFLICT(folder_id) DO UPDATE SET state = 'Invalidated'",
        params![folder],
    )?;
    Ok(())
}

/// Record a degradation, with the reason NFR-29 requires be surfaced rather than hidden.
///
/// # Errors
/// See [`IngestError`].
pub fn mark_degraded(store: &Connection, folder: i64, reason: &str) -> Result<(), IngestError> {
    store.execute(
        "INSERT INTO folder_sync_state (folder_id, state, degraded_reason) VALUES (?1, 'Degraded', ?2)
         ON CONFLICT(folder_id) DO UPDATE SET state = 'Degraded', degraded_reason = excluded.degraded_reason",
        params![folder, reason],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Upsert {
    /// Carries the identity D-83 just assigned, because FR-23's notification has to name it.
    Inserted(LocalId),
    Updated,
}

/// `folder` is `None` only for a message a search found in no folder this account knows; a
/// delta always names the folder it is walking.
pub(super) fn upsert(
    tx: &Transaction<'_>,
    folder: Option<i64>,
    remote: &RemoteMessageId,
    envelope: Option<&Envelope>,
    provenance: Provenance,
    ids: &LocalIdGenerator,
) -> Result<Upsert, IngestError> {
    let existing: Option<Vec<u8>> = tx
        .query_row(
            "SELECT id FROM message WHERE remote_id = ?1",
            params![remote.0],
            |r| r.get(0),
        )
        .ok();

    let local = match &existing {
        Some(bytes) => {
            let key: [u8; 16] = bytes.as_slice().try_into().unwrap_or([0; 16]);
            LocalId::from_bytes(key)
        }
        None => ids.next(),
    };

    if let Some(envelope) = envelope {
        let thread = thread_for(tx, envelope, local)?;
        let digest = join::digest(envelope);
        // Normalized once, here, before anything indexes or renders it — NFR-54. The store's
        // copy and the index's copy are the same string because they come from the same
        // call, which is the coupling D-81 requires be asserted rather than assumed.
        let subject = envelope
            .subject
            .as_deref()
            .map(|s| normalize::for_display(s).as_str().to_owned());
        let snippet = envelope
            .snippet
            .as_deref()
            .map(|s| normalize::for_display(s).as_str().to_owned());

        if existing.is_some() {
            // **The provenance is not rewritten.** A message already held keeps the
            // provenance it arrived with: FR-23 defines new mail as delivered-and-unread at
            // the moment of delivery, and a later discovery of the same message is not a
            // second arrival.
            tx.execute(
                "UPDATE message SET
                    internet_message_id = ?2, fallback_digest = ?3, digest_rule_version = ?4,
                    thread_id = ?5, received_at_millis = ?6, origination_millis = ?7,
                    sender = ?8, recipients = ?9, subject = ?10, snippet = ?11,
                    flags = ?12, size_bytes = ?13,
                    has_attachments = coalesce(?14, has_attachments)
                 WHERE id = ?1",
                params![
                    local.to_bytes().to_vec(),
                    envelope.internet_message_id,
                    digest.to_vec(),
                    join::DIGEST_RULE_VERSION,
                    thread.to_bytes().to_vec(),
                    i64::try_from(envelope.received_at_millis).unwrap_or(i64::MAX),
                    envelope
                        .origination_date_millis
                        .map(|m| i64::try_from(m).unwrap_or(i64::MAX)),
                    envelope.from.clone().unwrap_or_default(),
                    envelope.recipient_text(),
                    subject,
                    snippet,
                    flags::word(envelope.read, envelope.flagged),
                    i64::try_from(envelope.size_estimate).unwrap_or(i64::MAX),
                    // FR-20's `has:attachment`. An envelope that did not say leaves what an
                    // open recorded, as one that did not ask leaves FR-28's verdict.
                    envelope.attachments,
                ],
            )?;
            // A message first seen with no conversation had a thread of its own (#356). Now
            // that it has joined another, that row holds nothing, and nothing else will ever
            // retire it.
            tx.execute(
                "DELETE FROM thread WHERE id = ?1 AND remote_thread_id IS NULL
                   AND NOT EXISTS (SELECT 1 FROM message WHERE thread_id = ?1)",
                params![local.to_bytes().to_vec()],
            )?;
        } else {
            tx.execute(
                "INSERT INTO message (
                    id, remote_id, internet_message_id, fallback_digest, digest_rule_version,
                    thread_id, received_at_millis, origination_millis, sender, recipients,
                    subject, snippet, flags, size_bytes, provenance, has_attachments)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![
                    local.to_bytes().to_vec(),
                    remote.0,
                    envelope.internet_message_id,
                    digest.to_vec(),
                    join::DIGEST_RULE_VERSION,
                    thread.to_bytes().to_vec(),
                    i64::try_from(envelope.received_at_millis).unwrap_or(i64::MAX),
                    envelope
                        .origination_date_millis
                        .map(|m| i64::try_from(m).unwrap_or(i64::MAX)),
                    envelope.from.clone().unwrap_or_default(),
                    envelope.recipient_text(),
                    subject,
                    snippet,
                    flags::word(envelope.read, envelope.flagged),
                    i64::try_from(envelope.size_estimate).unwrap_or(i64::MAX),
                    provenance_name(provenance),
                    envelope.attachments.unwrap_or(false),
                ],
            )?;
        }
        write_tags(tx, local, &envelope.tags)?;
        write_authentication(tx, local, &envelope.authentication)?;
    } else if existing.is_none() {
        // A presence with no envelope. The message exists and nothing is known about it yet;
        // recording it as present is honest, and inventing content for it would not be.
        tx.execute(
            "INSERT INTO message (id, remote_id, fallback_digest, digest_rule_version,
                                  received_at_millis, sender, recipients, provenance)
             VALUES (?1, ?2, ?3, ?4, 0, '', '', ?5)",
            params![
                local.to_bytes().to_vec(),
                remote.0,
                vec![0u8; 32],
                join::DIGEST_RULE_VERSION,
                provenance_name(provenance),
            ],
        )?;
    }

    if let Some(folder) = folder {
        tx.execute(
            "INSERT OR IGNORE INTO message_location (message_id, folder_id) VALUES (?1, ?2)",
            params![local.to_bytes().to_vec(), folder],
        )?;
    }

    Ok(if existing.is_some() {
        Upsert::Updated
    } else {
        Upsert::Inserted(local)
    })
}

/// D-103: a thread has local identity, assigned at creation.
///
/// Where the provider offers a conversation identifier, FR-11 prefers it — so a message
/// whose conversation is already known joins the existing thread, and the identity that
/// survives is the one that was there. Threads never split.
///
/// A message whose envelope names no conversation is a thread of its own, and that thread is
/// a row like any other (#356): the message's foreign key needs it, and the eviction pass
/// retires it with its last message. Its identity is the message's own, which D-78 never
/// reuses, so a later message cannot collide with it; the same message seen again finds the
/// row there, and joins it rather than counting itself in a second time. Seen again with a
/// conversation nobody holds yet, it names its own row with that conversation, which is the
/// same message in the same thread; with one somebody holds, it joins that thread, and
/// [`upsert`] retires the row it left.
fn thread_for(
    tx: &Transaction<'_>,
    envelope: &Envelope,
    fallback: LocalId,
) -> Result<LocalId, IngestError> {
    let received = i64::try_from(envelope.received_at_millis).unwrap_or(i64::MAX);
    let subject = envelope
        .subject
        .as_deref()
        .map(|s| normalize::for_index(s).as_str().to_owned());
    let Some(remote) = envelope.thread_id.as_deref() else {
        tx.execute(
            "INSERT INTO thread (id, remote_thread_id, normalized_subject,
                                 last_activity_millis, message_count)
             VALUES (?1, NULL, ?2, ?3, 1)
             ON CONFLICT (id) DO UPDATE SET
                last_activity_millis = max(last_activity_millis, excluded.last_activity_millis)",
            params![fallback.to_bytes().to_vec(), subject, received],
        )?;
        return Ok(fallback);
    };
    let existing: Option<Vec<u8>> = tx
        .query_row(
            "SELECT id FROM thread WHERE remote_thread_id = ?1",
            params![remote],
            |r| r.get(0),
        )
        .ok();
    if let Some(bytes) = existing {
        let key: [u8; 16] = bytes.as_slice().try_into().unwrap_or([0; 16]);
        let id = LocalId::from_bytes(key);
        tx.execute(
            "UPDATE thread SET
                last_activity_millis = max(last_activity_millis, ?2),
                message_count = message_count + 1
             WHERE id = ?1",
            params![bytes, received],
        )?;
        return Ok(id);
    }
    tx.execute(
        "INSERT INTO thread (id, remote_thread_id, normalized_subject,
                             last_activity_millis, message_count)
         VALUES (?1, ?2, ?3, ?4, 1)
         ON CONFLICT (id) DO UPDATE SET
            remote_thread_id = coalesce(remote_thread_id, excluded.remote_thread_id),
            last_activity_millis = max(last_activity_millis, excluded.last_activity_millis)",
        params![fallback.to_bytes().to_vec(), remote, subject, received],
    )?;
    Ok(fallback)
}

/// FR-28: the verdict the account's server reported, stored on the message at ingest.
///
/// The row mirrors the envelope it came with, like the tags: an envelope that asked and heard
/// no verdict leaves none behind, so a stored row is never older than what the adapter last
/// said. **An envelope that did not ask says nothing**, and leaves the row as it is: on a
/// provider whose verdict is read once at open ([`store_opened_authentication`]), every later
/// refetch — a flag change, a search hit — is one of those, and erasing the verdict on it would
/// undo the open's read. What D-11 makes of the row is the open path's business, not this one's.
fn write_authentication(
    tx: &Connection,
    message: LocalId,
    report: &AuthenticationReport,
) -> Result<(), IngestError> {
    let key = message.to_bytes().to_vec();
    let verdict = match report {
        AuthenticationReport::Unasked => return Ok(()),
        AuthenticationReport::Reported(None) => {
            tx.execute(
                "DELETE FROM authentication_result WHERE message_id = ?1",
                params![key],
            )?;
            return Ok(());
        }
        AuthenticationReport::Reported(Some(verdict)) => verdict,
    };
    write_verdict(tx, &key, verdict)
}

/// Whether the store holds an FR-28 row for `message` — a verdict read, or a read that found
/// none (see [`store_opened_authentication`]).
///
/// # Errors
/// The store refused the read.
pub fn holds_authentication(store: &Connection, message: LocalId) -> Result<bool, IngestError> {
    Ok(store
        .query_row(
            "SELECT 1 FROM authentication_result WHERE message_id = ?1",
            params![message.to_bytes().to_vec()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// FR-28: store the verdict the open path read for one message through
/// [`Adapter::authentication`](sift_provider::adapter::Adapter::authentication).
///
/// **A read that found no believable verdict is stored too**, as a row that attests nothing,
/// which D-11 reads exactly as it reads no row — the strictest origin. It is there so the read
/// is made once: without it, every open of a message whose server said nothing would ask
/// again. [`AuthenticationReport::Unasked`] — an adapter that does not offer the read — writes
/// nothing.
///
/// # Errors
/// The store refused the write.
pub fn store_opened_authentication(
    store: &Connection,
    message: LocalId,
    report: &AuthenticationReport,
) -> Result<(), IngestError> {
    let AuthenticationReport::Reported(verdict) = report else {
        return Ok(());
    };
    write_verdict(
        store,
        &message.to_bytes(),
        &verdict.clone().unwrap_or_default(),
    )
}

fn write_verdict(
    tx: &Connection,
    key: &[u8],
    verdict: &sift_provider::authres::Verdict,
) -> Result<(), IngestError> {
    tx.execute(
        "INSERT OR REPLACE INTO authentication_result
             (message_id, signing_domain, sender_policy_pass, alignment_pass)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            key,
            verdict.signing_domain,
            verdict.sender_policy_pass,
            verdict.alignment_pass
        ],
    )?;
    Ok(())
}

pub(super) fn write_tags(
    tx: &Transaction<'_>,
    message: LocalId,
    tags: &[String],
) -> Result<(), IngestError> {
    let key = message.to_bytes().to_vec();
    tx.execute(
        "DELETE FROM message_tag WHERE message_id = ?1",
        params![key],
    )?;
    for tag in tags {
        let name = normalize::for_display(tag).as_str().to_owned();
        tx.execute(
            "INSERT OR IGNORE INTO tag (name) VALUES (?1)",
            params![name],
        )?;
        let id: i64 = tx.query_row("SELECT id FROM tag WHERE name = ?1", params![name], |r| {
            r.get(0)
        })?;
        tx.execute(
            "INSERT OR IGNORE INTO message_tag (message_id, tag_id) VALUES (?1, ?2)",
            params![key, id],
        )?;
    }
    Ok(())
}

/// Take a message out of one folder — and out of the store only where that was its last.
///
/// A message that is still in another folder is **not** deleted: on a provider whose
/// cardinality is one-or-more, leaving the inbox is an archive rather than a disappearance,
/// and deleting the row would lose a message the user can still see everywhere else.
///
/// Where `hold` is set — a [`MoveWindow`] that holds — a message leaving its last folder is
/// not deleted either: it keeps its row, loses its dead remote identifier, and waits for
/// [`settle_moves`] to rejoin it to an arrival or delete it.
pub(super) fn remove_from(
    tx: &Transaction<'_>,
    folder: i64,
    remote: &RemoteMessageId,
    hold: bool,
) -> Result<usize, IngestError> {
    let Ok(id) = tx.query_row::<Vec<u8>, _, _>(
        "SELECT id FROM message WHERE remote_id = ?1",
        params![remote.0],
        |r| r.get(0),
    ) else {
        return Ok(0);
    };
    tx.execute(
        "DELETE FROM message_location WHERE message_id = ?1 AND folder_id = ?2",
        params![id, folder],
    )?;
    let remaining: i64 = tx.query_row(
        "SELECT count(*) FROM message_location WHERE message_id = ?1",
        params![id],
        |r| r.get(0),
    )?;
    if remaining == 0 {
        if hold {
            tx.execute(
                "UPDATE message SET remote_id = NULL WHERE id = ?1",
                params![id],
            )?;
        } else {
            tx.execute("DELETE FROM message WHERE id = ?1", params![id])?;
        }
    }
    Ok(1)
}

const fn provenance_name(p: Provenance) -> &'static str {
    match p {
        Provenance::Delivered => "Delivered",
        Provenance::Discovered => "Discovered",
    }
}
