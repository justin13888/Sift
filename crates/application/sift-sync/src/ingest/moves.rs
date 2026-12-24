//! D-44's move window, and the settling that rejoins what it held.

use super::*;

/// D-44's move window: one sync round, across every folder it walks.
///
/// Under an identifier that does not survive a move, a move is reported as a removal from one
/// folder and a presence, under an identifier nobody has seen, in another — in either order,
/// on different pages, in different folders' deltas. So a window that **holds** keeps each
/// departure's row instead of deleting it, remembers each arrival, and [`settle_moves`] joins
/// the two once both sides of the round have been applied. A rejoined arrival takes back the
/// departed identity, so a selection, a queued intent or a notification that named it still
/// names the same message.
///
/// **A held departure is marked in the store, not only here.** Its row loses its remote
/// identifier (which is dead: the provider reissued it) along with its last location, so a
/// round that ends early — an error, a crash between two pages — leaves rows the next
/// [`settle_moves`] finds and resolves, rather than rows nothing will ever delete.
#[derive(Debug, Default)]
pub struct MoveWindow {
    pub(super) holding: bool,
    /// Set for a round that walks only some of the watched folders ([`MoveWindow::in_part`]).
    in_part: bool,
    pub(super) arrived: Vec<Arrived>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Arrived {
    pub(super) id: LocalId,
    pub(super) received_millis: u64,
    /// The folder it was applied to — carried so a recomputed newest still names it.
    pub(super) folder: i64,
    /// Whether the page counted it as FR-23 new mail.
    pub(super) delivered: bool,
}

impl MoveWindow {
    /// A window for an account, from its declared capability. One whose identifiers survive a
    /// move never holds: its removals are removals, and its presences are keyed on an
    /// identifier that already joins.
    #[must_use]
    pub fn for_account(identifier_survives_a_move: bool) -> Self {
        Self {
            holding: !identifier_survives_a_move,
            in_part: false,
            arrived: Vec::new(),
        }
    }

    /// The same window for a round that leaves some watched folders unwalked.
    ///
    /// A departure nothing rejoined may have arrived in a folder this round did not read, so
    /// it stays held in the store and the next round that walks them all settles it. Deleting
    /// it would cost a message moved from the inbox its identity, for nothing but the order
    /// the folders were read in.
    #[must_use]
    pub const fn in_part(mut self, in_part: bool) -> Self {
        self.in_part = in_part;
        self
    }

    /// Whether a message this round inserted is, by D-44's rule, one the account holds in a
    /// watched folder other than `walked`: the arriving half of a move whose other half is a
    /// departure nobody has read yet.
    ///
    /// Asked of a round [`MoveWindow::in_part`], which cannot rejoin the two on its own. A copy
    /// that never moves answers yes too, once: the message is no arrival the next time.
    ///
    /// # Errors
    /// See [`IngestError`].
    pub fn arrived_from_elsewhere(
        &self,
        store: &Connection,
        walked: i64,
    ) -> Result<bool, IngestError> {
        if self.arrived.is_empty() {
            return Ok(false);
        }
        let mut arrival = store.prepare(&format!("{HELD_SELECT} WHERE m.id = ?1"))?;
        // Scoped by thread, which is the store's own form of D-44's conversation.
        let mut elsewhere = store.prepare(&format!(
            "{HELD_SELECT} WHERE m.thread_id = ?1 AND m.id <> ?2 AND m.remote_id IS NOT NULL
               AND EXISTS (SELECT 1 FROM message_location l JOIN folder f ON f.id = l.folder_id
                           WHERE l.message_id = m.id AND l.folder_id <> ?3 AND f.watched = 1)"
        ))?;
        for a in &self.arrived {
            let Some(arrived) = arrival
                .query_row(params![a.id.to_bytes().to_vec()], Held::read)
                .optional()?
            else {
                continue;
            };
            let candidates = elsewhere
                .query_map(params![arrived.thread_id, arrived.id, walked], Held::read)?
                .collect::<Result<Vec<_>, _>>()?;
            // One at a time: which of two copies left is the whole round's to say, and here
            // either is reason enough to read it.
            if candidates
                .iter()
                .any(|c| join::rejoin(&[arrived.side()], &[c.side()]) == [join::Resolution::One(0)])
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether this window holds departures for [`settle_moves`].
    #[must_use]
    pub const fn holds(&self) -> bool {
        self.holding
    }
}

/// Close a [`MoveWindow`]: rejoin what arrived to what departed under D-44, delete every
/// departure nothing rejoined — unless the round was [`MoveWindow::in_part`] — and correct `report` — the round's summed report — for it.
///
/// One transaction. A rejoined arrival's row is folded into the departed one, which keeps its
/// local identity, its **provenance** (a message moved into a folder was not delivered there,
/// and FR-23 must not announce it) and everything cached against it, and takes the arrival's
/// remote identifier, envelope, flags, tags and locations. The arrival's row is then deleted;
/// its identity was never handed to anything but this round's report, which is corrected here.
///
/// An ambiguous arrival stays the distinct message it was inserted as, and is recorded as a
/// near miss. A window that does not hold does nothing.
///
/// # Errors
/// See [`IngestError`].
pub fn settle_moves(
    store: &mut Connection,
    window: &mut MoveWindow,
    report: &mut PageReport,
) -> Result<(), IngestError> {
    if !window.holding {
        return Ok(());
    }
    let arrived = core::mem::take(&mut window.arrived);
    let tx = store.transaction()?;

    // Every held departure, including any a round that ended early left behind. Found through
    // the store's `message_held` index, which holds only these rows, so a round that held
    // nothing reads nothing here.
    let departed: Vec<Held> = {
        let mut stmt = tx.prepare(HELD_DEPARTURES)?;
        let rows = stmt.query_map([], Held::read)?;
        rows.collect::<Result<_, _>>()?
    };
    // The arrivals still held as rows. One a later page of the same round removed again is
    // gone, and is not a candidate for anything.
    let mut arrivals: Vec<(Arrived, Held)> = Vec::with_capacity(arrived.len());
    {
        // Still present: an arrival a later page removed again is itself a held departure,
        // and must not be offered to itself.
        let mut stmt = tx.prepare(&format!(
            "{HELD_SELECT} WHERE m.id = ?1 AND m.remote_id IS NOT NULL"
        ))?;
        for a in arrived {
            if let Some(held) = stmt
                .query_row(params![a.id.to_bytes().to_vec()], Held::read)
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    e => Err(e),
                })?
            {
                arrivals.push((a, held));
            }
        }
    }

    let outcomes = if departed.is_empty() {
        Vec::new()
    } else {
        join::rejoin(
            &arrivals.iter().map(|(_, h)| h.side()).collect::<Vec<_>>(),
            &departed.iter().map(Held::side).collect::<Vec<_>>(),
        )
    };
    let mut kept = vec![false; departed.len()];
    let mut rejoined = Vec::new();
    for ((arrival, held), outcome) in arrivals.iter().zip(&outcomes) {
        match *outcome {
            join::Resolution::One(d) => {
                merge_into(&tx, &departed[d], held)?;
                kept[d] = true;
                rejoined.push(arrival.id);
                report.rejoined += 1;
                report.inserted = report.inserted.saturating_sub(1);
                if arrival.delivered {
                    report.delivered = report.delivered.saturating_sub(1);
                }
            }
            join::Resolution::Distinct { near_misses } if near_misses > 0 => {
                report.near_misses.push(NearMiss {
                    arrival: arrival.id,
                    candidates: near_misses,
                });
            }
            join::Resolution::Distinct { .. } => {}
        }
    }
    for (held, kept) in departed.iter().zip(kept) {
        if !kept && !window.in_part {
            tx.execute("DELETE FROM message WHERE id = ?1", params![held.id])?;
        }
    }
    tx.commit()?;

    // A rejoined arrival was never new mail. What FR-23 names is the newest of the rest, and
    // what its rules and its duplicate comparison see is the rest.
    if arrivals
        .iter()
        .any(|(a, _)| a.delivered && rejoined.contains(&a.id))
    {
        report.arrivals.retain(|a| !rejoined.contains(&a.id));
        report.newest = arrivals
            .iter()
            .filter(|(a, _)| a.delivered && !rejoined.contains(&a.id))
            .fold(None, |newest, (a, _)| {
                newer(
                    newest,
                    Some(Arrival {
                        id: a.id,
                        received_millis: a.received_millis,
                        folder: a.folder,
                    }),
                )
            });
    }
    Ok(())
}

/// Whether `message` is a departure a [`MoveWindow`] holds: it has no provider identifier to be
/// acted on by until a round that walks every watched folder settles it.
///
/// # Errors
/// See [`IngestError`].
pub fn is_held_departure(store: &Connection, message: LocalId) -> Result<bool, IngestError> {
    Ok(store
        .prepare_cached(&format!("{HELD_DEPARTURES} AND m.id = ?1"))?
        .exists(params![message.to_bytes().to_vec()])?)
}

/// What [`settle_moves`] reads of one side of a move.
#[derive(Debug)]
struct Held {
    id: Vec<u8>,
    thread_id: Option<Vec<u8>>,
    conversation: Option<String>,
    internet_message_id: Option<String>,
    digest: Vec<u8>,
    rule_version: u32,
}

/// Read from [`HELD_SELECT`]'s columns. The scope is the thread's **remote** conversation
/// identifier: a thread with none is a message's own fallback thread, and proposes nothing.
impl Held {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            thread_id: r.get(1)?,
            conversation: r.get(2)?,
            internet_message_id: r.get(3)?,
            digest: r.get(4)?,
            rule_version: r.get(5)?,
        })
    }

    fn side(&self) -> join::Side<'_> {
        join::Side {
            conversation: self.conversation.as_deref(),
            internet_message_id: self.internet_message_id.as_deref(),
            digest: &self.digest,
            rule_version: self.rule_version,
        }
    }
}

/// Fold an arrival's row into the departure it rejoined. The departure keeps its identity,
/// its provenance and what was cached against it (its body, its index text, its attachment
/// claims); everything the provider just said about the message comes from the arrival.
fn merge_into(tx: &Transaction<'_>, departed: &Held, arrival: &Held) -> Result<(), IngestError> {
    tx.execute(
        "UPDATE message AS d SET
            remote_id = a.remote_id, internet_message_id = a.internet_message_id,
            fallback_digest = a.fallback_digest, digest_rule_version = a.digest_rule_version,
            thread_id = a.thread_id, received_at_millis = a.received_at_millis,
            origination_millis = a.origination_millis, sender = a.sender,
            recipients = a.recipients, subject = a.subject, snippet = a.snippet,
            flags = a.flags, size_bytes = a.size_bytes
         FROM (SELECT * FROM message WHERE id = ?2) AS a
         WHERE d.id = ?1",
        params![departed.id, arrival.id],
    )?;
    tx.execute(
        "DELETE FROM message_tag WHERE message_id = ?1",
        params![departed.id],
    )?;
    tx.execute(
        "UPDATE message_tag SET message_id = ?1 WHERE message_id = ?2",
        params![departed.id, arrival.id],
    )?;
    tx.execute(
        "UPDATE OR IGNORE message_location SET message_id = ?1 WHERE message_id = ?2",
        params![departed.id, arrival.id],
    )?;
    // The arrival joined the departure's thread and counted itself into it. Two rows became
    // one, so the thread holds one message fewer than that count says — D-102's count is of
    // messages still held.
    if arrival.thread_id.is_some() && arrival.thread_id == departed.thread_id {
        tx.execute(
            "UPDATE thread SET message_count = max(message_count - 1, 1) WHERE id = ?1",
            params![arrival.thread_id],
        )?;
    }
    tx.execute("DELETE FROM message WHERE id = ?1", params![arrival.id])?;
    Ok(())
}
