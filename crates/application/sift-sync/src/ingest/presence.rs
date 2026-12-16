//! FR-20's attachment presence, owed to mail held before ingest recorded it (#288).
//!
//! An account that begins recording presence with its envelopes already holds messages whose
//! `has_attachments` is the column's default, and no delta names a held message again. Those
//! are asked for once more, through the ordinary envelope fetch, a page at a time in identity
//! order; the account row's `attachment_backfill` says how far that has got, and is null once
//! nothing is owed.

use super::*;

/// Record that this account's ingest records presence from now on, owing it to every message
/// already held. Nothing is owed by an empty store, and a debt already owed keeps its place.
/// Returns whether anything is now owed.
///
/// # Errors
/// See [`IngestError`].
pub fn owe_attachment_presence(store: &Connection) -> Result<bool, IngestError> {
    store.execute(
        "UPDATE account SET attachment_backfill = X''
         WHERE attachment_backfill IS NULL AND EXISTS (SELECT 1 FROM message)",
        [],
    )?;
    attachment_presence_owed(store)
}

/// Whether some message this account holds has never had its presence asked for. An account
/// with no row — a store being created — owes nothing.
///
/// # Errors
/// See [`IngestError`].
pub fn attachment_presence_owed(store: &Connection) -> Result<bool, IngestError> {
    Ok(store
        .query_row(
            "SELECT attachment_backfill IS NOT NULL FROM account LIMIT 1",
            [],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// The next page of what is owed: up to `limit` held messages after the backfill's place, in
/// identity order. `None` where nothing is owed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresencePage {
    /// What to ask the provider for. A held departure has no identifier to ask by and is
    /// passed over — its presence arrives with the envelope that rejoins it.
    pub ask: Vec<RemoteMessageId>,
    /// The identity of the last message the page covers, which is where the next one begins.
    pub through: Vec<u8>,
    /// No message follows this page, so settling it pays the debt.
    pub last: bool,
}

/// Read [`PresencePage`]'s next page.
///
/// # Errors
/// See [`IngestError`].
pub fn attachment_presence_page(
    store: &Connection,
    limit: usize,
) -> Result<Option<PresencePage>, IngestError> {
    let after: Option<Option<Vec<u8>>> = store
        .query_row("SELECT attachment_backfill FROM account LIMIT 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(Some(after)) = after else {
        return Ok(None);
    };
    let limit = limit.max(1);
    let mut stmt =
        store.prepare("SELECT id, remote_id FROM message WHERE id > ?1 ORDER BY id LIMIT ?2")?;
    let rows: Vec<(Vec<u8>, Option<String>)> = stmt
        .query_map(
            params![after, i64::try_from(limit).unwrap_or(i64::MAX)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<Result<_, _>>()?;
    let through = rows.last().map_or(after, |(id, _)| id.clone());
    let last = rows.len() < limit;
    // Asked in identifier order, as a delta page's envelopes are, so one page is one request
    // whatever order its messages were first written in.
    let mut ask: Vec<RemoteMessageId> = rows
        .into_iter()
        .filter_map(|(_, remote)| remote.map(RemoteMessageId))
        .collect();
    ask.sort();
    ask.dedup();
    Ok(Some(PresencePage { ask, through, last }))
}

/// Settle one page: record the presence each answered envelope stated, and move the
/// backfill's place past the page — or, where it was the last, clear the debt. One
/// transaction, so a page is either settled and passed or neither.
///
/// A message the provider did not answer for keeps the default: it is gone from the server,
/// and the delta that says so removes it.
///
/// # Errors
/// See [`IngestError`].
pub fn settle_attachment_presence(
    store: &mut Connection,
    page: &PresencePage,
    answered: &[Envelope],
) -> Result<(), IngestError> {
    let tx = store.transaction()?;
    for envelope in answered {
        if let Some(attachments) = envelope.attachments {
            tx.execute(
                "UPDATE message SET has_attachments = ?2 WHERE remote_id = ?1",
                params![envelope.id.0, attachments],
            )?;
        }
    }
    let place = (!page.last).then_some(page.through.as_slice());
    tx.execute(
        "UPDATE account SET attachment_backfill = ?1",
        params![place],
    )?;
    tx.commit()?;
    Ok(())
}
