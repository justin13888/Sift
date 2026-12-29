//! A delta page and its cursor, applied in one transaction.

use super::*;

/// What a page did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageReport {
    pub inserted: usize,
    pub updated: usize,
    pub removed: usize,
    /// Arrivals — messages the delta reported as *delivered*, that were not held before, and
    /// that were **unread at that moment**. FR-23's definition of new mail, recorded at the only
    /// moment it can be.
    ///
    /// A delivered message already read when it arrived — read on another device before this
    /// turn reached it — is not new mail, and neither is one whose envelope did not come back:
    /// nothing says whether it was read, and a notification with nothing to say is noise.
    pub delivered: usize,
    /// The most recently received of those arrivals — what FR-23's notification names and
    /// opens. `None` exactly when `delivered` is zero.
    pub newest: Option<Arrival>,
    /// Every one of those arrivals, with the folder it arrived in — what FR-23's per-folder
    /// rules and its one-banner-per-duplicate comparison are applied to. `delivered` is its
    /// length and `newest` its latest; the two are kept because a count and a name are what
    /// most readers want, and this is what the few that must look closer read.
    ///
    /// Bounded by what one walk applies: a page per folder per fire on the wheel's path.
    pub arrivals: Vec<Arrival>,
    /// Moves D-44 rejoined: an arrival that took back the local identity of the message that
    /// departed in the same window. Not counted in `inserted` — no message was created.
    pub rejoined: usize,
    /// Arrivals the scope proposed candidates for and the join refused — D-44's near misses,
    /// recorded for the FR-33 debug view rather than passed over silently.
    pub near_misses: Vec<NearMiss>,
    /// Messages D-53's backfill listed and did not fetch, because NFR-52's budget had bound
    /// the walk ([`crate::budget`]) — the mail local search no longer covers, counted.
    pub passed_over: usize,
    /// Whether a folder was left with more to read: its pages for this turn ran out, or its
    /// cursor died. A folder that was live stays so, and the store is behind it until a later
    /// turn has read the rest.
    pub unfinished: bool,
}

/// An arrival D-44 could have joined and did not, because the candidates the scope proposed
/// did not corroborate to exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NearMiss {
    /// The arrival, which kept the new identity it was given.
    pub arrival: LocalId,
    /// How many departures the scope proposed for it.
    pub candidates: usize,
}

/// One message FR-23 counts as new mail, as much of it as a notification needs to name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrival {
    pub id: LocalId,
    /// D-55's server-assigned received time — what "newest" is ordered by.
    pub received_millis: u64,
    /// The local identity of the folder the delta delivered it to — D-83's key, which is what
    /// FR-23's per-folder rules are written against.
    pub folder: i64,
}

impl PageReport {
    /// Fold another turn's report into this one.
    ///
    /// **One place, because it is summed in two.** A field added here and forgotten at one of
    /// the call sites would be a count that is right for one folder and wrong for an account.
    pub fn absorb(&mut self, other: &Self) {
        self.inserted += other.inserted;
        self.updated += other.updated;
        self.removed += other.removed;
        self.delivered += other.delivered;
        self.newest = newer(self.newest, other.newest);
        self.arrivals.extend_from_slice(&other.arrivals);
        self.rejoined += other.rejoined;
        self.near_misses.extend_from_slice(&other.near_misses);
        self.passed_over += other.passed_over;
        self.unfinished |= other.unfinished;
    }

    fn arrived(&mut self, arrival: Arrival) {
        self.delivered += 1;
        self.newest = newer(self.newest, Some(arrival));
        self.arrivals.push(arrival);
    }
}

/// The later of two arrivals, by received time and then by identity — D-55's own order.
pub(super) fn newer(a: Option<Arrival>, b: Option<Arrival>) -> Option<Arrival> {
    match (a, b) {
        (Some(a), Some(b)) => Some(
            if (b.received_millis, b.id.as_u128()) > (a.received_millis, a.id.as_u128()) {
                b
            } else {
                a
            },
        ),
        (a, None) => a,
        (None, b) => b,
    }
}

/// Apply one delta page and advance its cursor, **in one transaction**.
///
/// `envelopes` are what the adapter returned for the identifiers this page names. A change
/// whose envelope is missing is applied for what it is — a presence, a removal — without
/// inventing content for it.
///
/// A removal is applied at once: a message leaving its last folder leaves the store. On an
/// account whose identifiers do not survive a move, that turns every move into a delete and an
/// arrival — which [`apply_page_within`] and a [`MoveWindow`] exist to avoid.
///
/// # Errors
/// See [`IngestError`].
pub fn apply_page(
    store: &mut Connection,
    folder: i64,
    page: &Delta,
    envelopes: &[Envelope],
    ids: &LocalIdGenerator,
) -> Result<PageReport, IngestError> {
    apply_page_within(
        store,
        folder,
        page,
        envelopes,
        ids,
        &mut MoveWindow::default(),
    )
}

/// [`apply_page`], inside a [`MoveWindow`]. The page and its cursor are still one
/// transaction; what a holding window changes is only that a message leaving its last folder
/// is held for [`settle_moves`] rather than deleted.
///
/// # Errors
/// See [`IngestError`].
pub fn apply_page_within(
    store: &mut Connection,
    folder: i64,
    page: &Delta,
    envelopes: &[Envelope],
    ids: &LocalIdGenerator,
    window: &mut MoveWindow,
) -> Result<PageReport, IngestError> {
    let tx = store.transaction()?;
    let mut report = PageReport::default();
    // Remembered only once the transaction commits: an arrival from a page that rolled back
    // was never written, and settling it would reach for a row that does not exist.
    let mut arrived = Vec::new();

    for change in &page.changes {
        match change {
            Change::Present { id, provenance } => {
                let envelope = envelopes.iter().find(|e| e.id == *id);
                let outcome = upsert(&tx, Some(folder), id, envelope, *provenance, ids)?;
                match outcome {
                    Upsert::Inserted(local) => {
                        report.inserted += 1;
                        // FR-23: delivered, **and unread at this moment**.
                        let delivered = *provenance == Provenance::Delivered
                            && envelope.is_some_and(|e| !e.read);
                        if let Some(envelope) = envelope {
                            if delivered {
                                report.arrived(Arrival {
                                    id: local,
                                    received_millis: envelope.received_at_millis,
                                    folder,
                                });
                            }
                            // Only an arrival with an envelope has anything D-44 could scope
                            // or corroborate on.
                            if window.holding {
                                arrived.push(Arrived {
                                    id: local,
                                    received_millis: envelope.received_at_millis,
                                    folder,
                                    delivered,
                                });
                            }
                        }
                    }
                    Upsert::Updated => report.updated += 1,
                }
            }
            Change::FlagsChanged { id } => {
                if let Some(envelope) = envelopes.iter().find(|e| e.id == *id) {
                    let changed = tx.execute(
                        "UPDATE message SET flags = ?2 WHERE remote_id = ?1",
                        params![id.0, flags::word(envelope.read, envelope.flagged)],
                    )?;
                    report.updated += changed;
                    // A label change is a tag change as often as a read-state one (FR-37),
                    // and the refetched envelope is the provider's whole word on both.
                    // Without this, a tag removed anywhere stays on the message here (#312).
                    let local: Option<Vec<u8>> = tx
                        .query_row(
                            "SELECT id FROM message WHERE remote_id = ?1",
                            params![id.0],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(local) = local.and_then(|k| <[u8; 16]>::try_from(k).ok()) {
                        write_tags(&tx, LocalId::from_bytes(local), &envelope.tags)?;
                    }
                }
            }
            Change::Removed { id } => {
                report.removed += remove_from(&tx, folder, id, window.holding)?;
            }
        }
    }

    // The cursor, in the same transaction as the change it describes. This is the line the
    // module exists for.
    //
    // Only a first walk is `Backfilling` while it has pages to go (D-82: nothing leaves Live or
    // Degraded for it). A recovery stays `Recovering` until it walks to the end, and a live
    // delta stays `Live` across its pages — a delta degraded on the way is live again on its
    // first good page — rather than reading as a first backfill from its second page, which
    // is what NFR-52's latch binds (`crate::budget`). The end of the walk leaves that latch,
    // as the record of the history it passed over, for a raised budget to resume (#357).
    tx.execute(
        "INSERT INTO folder_sync_state (folder_id, state, cursor, last_success_millis)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(folder_id) DO UPDATE SET
            state = CASE
                WHEN excluded.state = 'Backfilling'
                     AND folder_sync_state.state = 'Recovering' THEN 'Recovering'
                WHEN excluded.state = 'Backfilling'
                     AND folder_sync_state.state IN ('Live', 'Degraded') THEN 'Live'
                ELSE excluded.state END,
            cursor = excluded.cursor,
            last_success_millis = excluded.last_success_millis",
        params![
            folder,
            if page.more { "Backfilling" } else { "Live" },
            page.next.0,
            now_millis()
        ],
    )?;
    tx.commit()?;
    window.arrived.extend(arrived);
    Ok(report)
}

/// Write one page of a resumed history walk (#357): the `envelopes` it fetched, for mail the
/// account did not hold, and the walk's position, **in one transaction**. The folder's own
/// cursor and state are the live delta's and are not touched.
///
/// Everything it writes is discovered, never delivered — history the budget passed over is
/// not new mail, whatever the page called it — so it reports no arrivals (FR-23, D-84).
///
/// # Errors
/// See [`IngestError`].
pub fn apply_history_page(
    store: &mut Connection,
    folder: i64,
    envelopes: &[Envelope],
    ids: &LocalIdGenerator,
    next: &sift_provider::adapter::Cursor,
    more: bool,
    budget: u64,
) -> Result<PageReport, IngestError> {
    let tx = store.transaction()?;
    let mut report = PageReport::default();
    for envelope in envelopes {
        match upsert(
            &tx,
            Some(folder),
            &envelope.id,
            Some(envelope),
            Provenance::Discovered,
            ids,
        )? {
            Upsert::Inserted(_) => report.inserted += 1,
            Upsert::Updated => report.updated += 1,
        }
    }
    crate::budget::history_walked(&tx, folder, next, more, budget)?;
    tx.commit()?;
    Ok(report)
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
