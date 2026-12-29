//! NFR-14 and D-102 — the body cache: what an open fetched, kept under a byte budget.
//!
//! # What an entry is
//!
//! One row per message in the account's store (schema version 5): the provider's description
//! of the message's parts, the bytes of the parts the open chose, the event an invitation
//! describes (FR-45), what they cost against the budget, when the message was last opened, and
//! D-102's *retired* mark. **Never an attachment** — the open keeps the chosen body part, and
//! of a calendar part only the few fields its summary shows.
//!
//! The cache is a tier and not the truth (D-73): anything here may go at any moment, and the
//! open that misses fetches it again. That is what lets [`get`] treat an entry it cannot read
//! as a miss and drop it rather than report an error.
//!
//! # The budget, and the order eviction takes
//!
//! `cache.budget-bytes` and `cache.budget-days` are NFR-14's "2 GB or 90 days, whichever binds
//! first". Age binds on its own; bytes bind once the cache is over budget, and then eviction
//! runs **in one batch down to [`LOW_WATER`] of the budget** rather than one entry per
//! insertion. Within a batch it takes **retired** entries first — messages held only in Archive
//! or Trash, or in no folder at all — and then the **least recently opened**. Whatever is open
//! in a reader or named by a queued intent is spared, and the overshoot that sparing causes is
//! reported rather than hidden. The order itself is `sift_blobs::evict`'s, decided once.
//!
//! A pass runs after every sync's store step ([`crate::App::sync_held`]), and after a [`put`]
//! that takes the cache past its budget — so the cap holds while sync is paused or offline,
//! and the batch keeps that from becoming a pass per open.
//!
//! # Prefetched entries
//!
//! D-73's prefetch ([`crate::prefetch`]) stores what an open would have fetched, with **no
//! last-opened time** ([`put_unopened`]): a body nobody has read ranks behind every body
//! somebody opened when the budget binds, and ages from when it was stored. The open that reads
//! it sets the time, as any open does.
//!
//! # The governor
//!
//! The cache holds its entries on disk, inside the account database, and nothing of it in
//! memory between calls: an entry is read for the open that asked and dropped with it. So it
//! has nothing for D-93's tiers to shed. Its report is a disk figure, and is kept out of the
//! memory residual for that reason.

use rusqlite::{Connection, OptionalExtension};
use sift_blobs::evict::{Entry, Pass};
use sift_foundation::identity::LocalId;
use sift_mime::calendar::{Invitation, Kind, Moment, Organizer};
use sift_mime::select::PartDescriptor;
use sift_observe::cache::Report;
use sift_provider::adapter::SpecialUse;
use sift_subsystem::Subsystem;
use std::collections::{BTreeMap, BTreeSet};

use crate::App;

/// The fraction of the budget a pass evicts down to.
///
/// Below the budget rather than to it, so the open after a pass does not start another: the
/// hysteresis D-102 asks for. A hypothesis like every number here.
pub const LOW_WATER: f64 = 0.9;

/// What the cache answers to in a report.
pub const NAME: &str = "body-cache";

/// One day, in the milliseconds `cache.budget-days` is measured against.
const DAY_MILLIS: u64 = 24 * 60 * 60 * 1000;

/// The format of the encoded structure. An entry in another is a miss, and is dropped.
const FORMAT: u8 = 1;

/// The format of the encoded parts: 2 ends with the invitation (FR-45), and 1 is the same
/// without it.
///
/// **An entry in 1 is still read**, because dropping every one at an update would take away
/// what offline reading rests on (FR-12) — except where its structure lists a calendar part.
/// That one is a miss, so the invitation is fetched again and opens with its event.
const PARTS_FORMAT: u8 = 2;

/// A cached body: the message's structure, and the parts its open fetched.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Body {
    pub structure: Vec<PartDescriptor>,
    /// `(part identifier, bytes)`, for the parts an open asked the provider for.
    pub parts: Vec<(String, Vec<u8>)>,
    /// FR-45's event, as it was read: raw, and normalized when it is shown.
    pub invitation: Option<Invitation>,
}

impl Body {
    /// The bytes of one part, where the entry holds them.
    #[must_use]
    pub fn part(&self, id: &str) -> Option<&[u8]> {
        self.parts
            .iter()
            .find(|(part, _)| part == id)
            .map(|(_, bytes)| bytes.as_slice())
    }
}

/// What the cache has done since the process started — the counters its report carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// What one eviction pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tended {
    /// Entries removed, retired and age-expired included.
    pub evicted: usize,
    pub freed_bytes: u64,
    /// How far what was spared left the cache over its budget. Reported, never hidden.
    pub over_budget_by: u64,
}

/// Read one message's cached body, and record that it was opened now.
///
/// `None` is a miss. An entry this build cannot decode is a miss too, and is removed: the
/// cache may discard anything (D-73), and the open that follows fetches it again.
#[must_use]
pub fn get(store: &Connection, message: LocalId, now_millis: u64) -> Option<Body> {
    let key = message.to_bytes().to_vec();
    let row: Option<(Vec<u8>, Vec<u8>)> = store
        .query_row(
            "SELECT structure, parts FROM body_cache WHERE message_id = ?1",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let (structure, parts) = row?;
    let Some(body) = decode(&structure, &parts) else {
        let _ = store.execute("DELETE FROM body_cache WHERE message_id = ?1", [&key]);
        return None;
    };
    let _ = store.execute(
        "UPDATE body_cache SET opened_millis = ?2 WHERE message_id = ?1",
        rusqlite::params![key, millis(now_millis)],
    );
    Some(body)
}

/// Keep a message's fetched body, opened now. Replaces what was there.
///
/// Returns what the entry costs against the budget. The retired mark is computed here from
/// where the message is, so an entry is ordered correctly before the next sync recomputes it.
///
/// # Errors
/// The store refused the write. A caller treats that as "not cached", never as a reason to
/// withhold the message.
pub fn put(
    store: &Connection,
    message: LocalId,
    body: &Body,
    now_millis: u64,
) -> Result<u64, String> {
    write(store, message, body, now_millis, Some(now_millis))
}

/// Keep a body nobody has opened yet — D-73's prefetch — stored now and opened never.
///
/// **The last-opened time is not set**, so the entry is not a read: it ranks behind every
/// entry somebody did open when the budget binds, and it ages from when it was stored. The
/// open that reads it sets the time, as any open does.
///
/// # Errors
/// As [`put`].
pub fn put_unopened(
    store: &Connection,
    message: LocalId,
    body: &Body,
    now_millis: u64,
) -> Result<u64, String> {
    write(store, message, body, now_millis, None)
}

/// `opened_millis` of zero is "never opened": no wall clock reads zero for an open.
fn write(
    store: &Connection,
    message: LocalId,
    body: &Body,
    now_millis: u64,
    opened_millis: Option<u64>,
) -> Result<u64, String> {
    let structure = encode_structure(&body.structure);
    let parts = encode_parts(&body.parts, body.invitation.as_ref());
    let bytes = (structure.len() + parts.len()) as u64;
    store
        .execute(
            &format!(
                "INSERT OR REPLACE INTO body_cache
                     (message_id, bytes, stored_millis, opened_millis, retired, structure, parts)
                 SELECT ?1, ?2, ?3, ?8, {RETIRED}, ?6, ?7"
            ),
            rusqlite::params![
                message.to_bytes().to_vec(),
                millis(bytes),
                millis(now_millis),
                retired_uses()[0],
                retired_uses()[1],
                structure,
                parts,
                millis(opened_millis.unwrap_or(0)),
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// Whether the message `body_cache.message_id` / `?1` names is held only in Archive or Trash,
/// or in no folder at all. `?4` and `?5` are the two special uses.
const RETIRED: &str = "(NOT EXISTS (
    SELECT 1 FROM message_location l JOIN folder f ON f.id = l.folder_id
    WHERE l.message_id = ?1
      AND (f.special_use IS NULL OR f.special_use NOT IN (?4, ?5))))";

/// The two special uses whose messages D-102 retires, as the store spells them.
fn retired_uses() -> [&'static str; 2] {
    [
        sift_sync::ingest::special_use_name(SpecialUse::Archive),
        sift_sync::ingest::special_use_name(SpecialUse::Trash),
    ]
}

/// D-102's mark, recomputed for every entry in one account from where its message is now.
///
/// Writes only the entries whose mark changed, so a sync that moved nothing writes nothing.
///
/// # Errors
/// The store refused the statement.
pub fn retire(store: &Connection) -> Result<usize, String> {
    let [archive, trash] = retired_uses();
    store
        .execute(
            "UPDATE body_cache SET retired = 1 - retired
             WHERE retired <> (NOT EXISTS (
                 SELECT 1 FROM message_location l JOIN folder f ON f.id = l.folder_id
                 WHERE l.message_id = body_cache.message_id
                   AND (f.special_use IS NULL OR f.special_use NOT IN (?1, ?2))))",
            [archive, trash],
        )
        .map_err(|e| e.to_string())
}

/// `(entries, live bytes)` in one account's cache.
#[must_use]
pub fn live(store: &Connection) -> (u64, u64) {
    store
        .query_row(
            "SELECT count(*), coalesce(sum(bytes), 0) FROM body_cache",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .map(|(n, b)| (n.max(0).unsigned_abs(), b.max(0).unsigned_abs()))
        .unwrap_or((0, 0))
}

/// Every entry in one account, as eviction sees it — without reading a body — with the time
/// its age is measured from.
///
/// An entry's last use is when it was last opened, and a prefetched entry nobody has opened
/// has none: it ranks behind every opened entry, and ages from when it was stored.
fn entries(
    store: &Connection,
    queued: &BTreeSet<LocalId>,
    open: &[LocalId],
) -> Result<Vec<(Entry, u64)>, String> {
    let mut stmt = store
        .prepare("SELECT message_id, bytes, opened_millis, retired, stored_millis FROM body_cache")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (key, bytes, opened, retired, stored) = row.map_err(|e| e.to_string())?;
        let Ok(key) = <[u8; 16]>::try_from(key.as_slice()) else {
            continue;
        };
        let message = LocalId::from_bytes(key);
        let opened = opened.max(0).unsigned_abs();
        out.push((
            Entry {
                message: message.as_u128(),
                bytes: bytes.max(0).unsigned_abs(),
                last_used_millis: opened,
                retired: retired != 0,
                has_queued_intent: queued.contains(&message),
                is_open_in_a_reader: open.contains(&message),
            },
            if opened == 0 {
                stored.max(0).unsigned_abs()
            } else {
                opened
            },
        ));
    }
    Ok(out)
}

/// Remove entries, in one transaction.
fn remove(store: &Connection, messages: &[u128]) -> Result<(), String> {
    let tx = store.unchecked_transaction().map_err(|e| e.to_string())?;
    for m in messages {
        tx.execute(
            "DELETE FROM body_cache WHERE message_id = ?1",
            [LocalId::from_u128(*m).to_bytes().to_vec()],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// One pass over `entries` under a byte budget and an age cutoff: expired first, whatever
/// the budget, then the budget's batch to [`LOW_WATER`].
#[must_use]
pub fn plan(entries: &[Entry], budget_bytes: u64, cutoff_millis: u64) -> Pass {
    let aged: Vec<(Entry, u64)> = entries
        .iter()
        .map(|e| (e.clone(), e.last_used_millis))
        .collect();
    plan_aged(&aged, budget_bytes, cutoff_millis)
}

/// [`plan`], with each entry's age measured from the time beside it rather than from its last
/// use — which differ only for a prefetched entry nobody has opened.
fn plan_aged(aged: &[(Entry, u64)], budget_bytes: u64, cutoff_millis: u64) -> Pass {
    let by_age: Vec<Entry> = aged
        .iter()
        .map(|(e, from)| Entry {
            last_used_millis: *from,
            ..e.clone()
        })
        .collect();
    let expired = sift_blobs::evict::evict_expired(&by_age, cutoff_millis);
    let gone: BTreeSet<u128> = expired.evicted.iter().copied().collect();
    let rest: Vec<Entry> = aged
        .iter()
        .map(|(e, _)| e)
        .filter(|e| !gone.contains(&e.message))
        .cloned()
        .collect();
    let mut pass = sift_blobs::evict::evict_to_budget(&rest, budget_bytes, LOW_WATER);
    pass.freed_bytes += expired.freed_bytes;
    let mut evicted = expired.evicted;
    evicted.append(&mut pass.evicted);
    pass.evicted = evicted;
    pass
}

impl App {
    /// The body cache's `get`: a message's cached body, where one is held, recorded as opened
    /// now.
    pub fn cached_body(&mut self, message: LocalId) -> Option<Body> {
        let now = self.clock.wall_millis();
        let body = self
            .owner_of_stored(message)
            .and_then(|owner| self.accounts.get(&owner))
            .and_then(|account| get(&account.store.store, message, now));
        self.count_lookup(body.is_some());
        body
    }

    /// The body cache's `put`: keep what a message's open fetched.
    ///
    /// A put that takes the cache past its budget runs a pass, sparing the message just put.
    ///
    /// # Errors
    /// No account holds the message, or the store refused the write.
    pub fn cache_body(&mut self, message: LocalId, body: &Body) -> Result<(), String> {
        let now = self.clock.wall_millis();
        let owner = self
            .owner_of_stored(message)
            .ok_or("no account holds this message")?;
        let account = self.accounts.get(&owner).ok_or("the account vanished")?;
        put(&account.store.store, message, body, now)?;
        self.tend_over_budget(message);
        Ok(())
    }

    /// Run a pass where the cache is past its budget, sparing the message just put.
    pub(crate) fn tend_over_budget(&mut self, put: LocalId) {
        if self.body_cache_live().1 > self.body_cache_budget().0 {
            self.tend_bodies(Some(put));
        }
    }

    /// The cache's report: live size, entries, budget, and what it has done.
    ///
    /// The same [`Report`] every declared cache gives, so FR-34's panel and the harness read it
    /// as they read any other. `capacity_bytes` is the configured budget.
    #[must_use]
    pub fn body_cache_report(&self) -> Report {
        let (entries, live_bytes) = self.body_cache_live();
        let counters = self.body_cache;
        Report {
            name: NAME,
            owner: Subsystem::Blobs,
            live_bytes,
            entries,
            capacity_bytes: self.body_cache_budget().0,
            hits: counters.hits,
            misses: counters.misses,
            evictions: counters.evictions,
        }
    }

    /// D-102's pass, as a sync's store step runs it: recompute every account's retired marks,
    /// then evict expired entries and, over budget, a batch down to [`LOW_WATER`].
    pub fn tend_body_cache(&mut self) -> Tended {
        self.tend_bodies(None)
    }

    pub(crate) fn count_lookup(&mut self, hit: bool) {
        if hit {
            self.body_cache.hits += 1;
        } else {
            self.body_cache.misses += 1;
        }
    }

    /// Whether the cache has room for more without a pass: under [`LOW_WATER`] of its budget,
    /// so what D-73's prefetch adds never makes an eviction of something somebody opened.
    pub(crate) fn body_cache_has_room(&self) -> bool {
        let budget = self.body_cache_budget().0;
        (self.body_cache_live().1 as f64) < budget as f64 * LOW_WATER
    }

    /// `(entries, live bytes)` across every account.
    fn body_cache_live(&self) -> (u64, u64) {
        self.accounts
            .values()
            .map(|a| live(&a.store.store))
            .fold((0, 0), |(n, b), (m, c)| (n + m, b + c))
    }

    /// `(bytes, days)`, as configured. A negative value is read as zero: nothing is kept.
    fn body_cache_budget(&self) -> (u64, u64) {
        let number = |key: &str| match self.setting(key) {
            Ok(crate::settings::Value::Number(n)) => n.max(0).unsigned_abs(),
            _ => 0,
        };
        (number("cache.budget-bytes"), number("cache.budget-days"))
    }

    fn tend_bodies(&mut self, opening: Option<LocalId>) -> Tended {
        let now = self.clock.wall_millis();
        let (budget, days) = self.body_cache_budget();
        let cutoff = now.saturating_sub(days.saturating_mul(DAY_MILLIS));
        let open: Vec<LocalId> = self.open_message.into_iter().chain(opening).collect();

        let mut all = Vec::new();
        let mut whose: BTreeMap<u128, String> = BTreeMap::new();
        for (name, account) in &self.accounts {
            let store = &account.store.store;
            let _ = retire(store);
            let queued: BTreeSet<LocalId> = account
                .queue
                .entries()
                .iter()
                .filter(|q| q.state != sift_mutations::intent::State::Settled)
                .map(|q| q.message)
                .collect();
            let Ok(found) = entries(store, &queued, &open) else {
                continue;
            };
            for (e, _) in &found {
                whose.insert(e.message, name.clone());
            }
            all.extend(found);
        }

        let pass = plan_aged(&all, budget, cutoff);
        let mut by_account: BTreeMap<&str, Vec<u128>> = BTreeMap::new();
        for m in &pass.evicted {
            if let Some(name) = whose.get(m) {
                by_account.entry(name).or_default().push(*m);
            }
        }
        let mut tended = Tended {
            over_budget_by: pass.over_budget_by,
            ..Tended::default()
        };
        for (name, messages) in by_account {
            let Some(account) = self.accounts.get(name) else {
                continue;
            };
            if remove(&account.store.store, &messages).is_ok() {
                tended.evicted += messages.len();
                tended.freed_bytes += all
                    .iter()
                    .filter(|(e, _)| messages.contains(&e.message))
                    .map(|(e, _)| e.bytes)
                    .sum::<u64>();
            }
        }
        self.body_cache.evictions += tended.evicted as u64;
        tended
    }
}

fn millis(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

// ── The two encoded columns ────────────────────────────────────────────────────────────────
//
// A version byte, then length-prefixed fields. Read with every length checked against what is
// left, so a damaged row is a miss rather than a panic or an allocation the size of a lie.

fn field(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn encode_structure(parts: &[PartDescriptor]) -> Vec<u8> {
    let mut out = vec![FORMAT];
    out.extend_from_slice(&(parts.len() as u64).to_le_bytes());
    for p in parts {
        field(&mut out, p.id.as_bytes());
        field(&mut out, p.media_type.as_bytes());
        match &p.filename {
            Some(name) => {
                out.push(1);
                field(&mut out, name.as_bytes());
            }
            None => out.push(0),
        }
        out.extend_from_slice(&p.size.to_le_bytes());
    }
    out
}

fn encode_parts(parts: &[(String, Vec<u8>)], invitation: Option<&Invitation>) -> Vec<u8> {
    let mut out = vec![PARTS_FORMAT];
    out.extend_from_slice(&(parts.len() as u64).to_le_bytes());
    for (id, bytes) in parts {
        field(&mut out, id.as_bytes());
        field(&mut out, bytes);
    }
    encode_invitation(&mut out, invitation);
    out
}

fn optional(out: &mut Vec<u8>, text: Option<&str>) {
    out.push(u8::from(text.is_some()));
    if let Some(text) = text {
        field(out, text.as_bytes());
    }
}

fn encode_invitation(out: &mut Vec<u8>, invitation: Option<&Invitation>) {
    let Some(i) = invitation else {
        out.push(0);
        return;
    };
    out.push(match i.kind {
        Kind::Request => 1,
        Kind::Update => 2,
        Kind::Cancellation => 3,
    });
    for text in [
        &i.title,
        &i.location,
        &i.organizer.name,
        &i.organizer.address,
    ] {
        optional(out, text.as_deref());
    }
    for moment in [&i.start, &i.end] {
        let (form, zone) = match moment {
            None => (0, None),
            Some(Moment::Instant(_)) => (1, None),
            Some(Moment::Day(_)) => (2, None),
            Some(Moment::Local { zone, .. }) => (3, zone.as_deref()),
        };
        out.push(form);
        if let Some(moment) = moment {
            out.extend_from_slice(&moment.millis().to_le_bytes());
        }
        if form == 3 {
            optional(out, zone);
        }
    }
    out.push(u8::from(i.repeats));
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn number(&mut self) -> Option<u64> {
        self.take(8)
            .and_then(|b| <[u8; 8]>::try_from(b).ok())
            .map(u64::from_le_bytes)
    }

    fn field(&mut self) -> Option<&'a [u8]> {
        let n = usize::try_from(self.number()?).ok()?;
        self.take(n)
    }

    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.field()?.to_vec()).ok()
    }

    fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// Text that may be absent: `Some(None)` where it is, `None` where the row is damaged.
    fn optional(&mut self) -> Option<Option<String>> {
        if self.flag()? {
            self.text().map(Some)
        } else {
            Some(None)
        }
    }

    fn moment(&mut self) -> Option<Option<Moment>> {
        let form = self.byte()?;
        if form == 0 {
            return Some(None);
        }
        let millis = self.number()?.cast_signed();
        Some(Some(match form {
            1 => Moment::Instant(millis),
            2 => Moment::Day(millis),
            3 => Moment::Local {
                millis,
                zone: self.optional()?,
            },
            _ => return None,
        }))
    }

    fn invitation(&mut self) -> Option<Option<Invitation>> {
        let kind = match self.byte()? {
            0 => return Some(None),
            1 => Kind::Request,
            2 => Kind::Update,
            3 => Kind::Cancellation,
            _ => return None,
        };
        Some(Some(Invitation {
            kind,
            title: self.optional()?,
            location: self.optional()?,
            organizer: Organizer {
                name: self.optional()?,
                address: self.optional()?,
            },
            start: self.moment()?,
            end: self.moment()?,
            repeats: self.flag()?,
        }))
    }

    /// A count, bounded by what is left — each item takes at least one byte.
    fn count(&mut self) -> Option<usize> {
        let n = usize::try_from(self.number()?).ok()?;
        (n <= self.0.len()).then_some(n)
    }
}

fn decode(structure: &[u8], parts: &[u8]) -> Option<Body> {
    let mut r = Reader(structure);
    if r.byte()? != FORMAT {
        return None;
    }
    let n = r.count()?;
    let mut descriptors = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.text()?;
        let media_type = r.text()?;
        let filename = match r.byte()? {
            0 => None,
            1 => Some(r.text()?),
            _ => return None,
        };
        let size = r.number()?;
        descriptors.push(PartDescriptor {
            id,
            media_type,
            filename,
            size,
        });
    }
    if !r.0.is_empty() {
        return None;
    }

    let mut r = Reader(parts);
    let says_invitation = match r.byte()? {
        PARTS_FORMAT => true,
        1 if sift_mime::calendar::calendar_part(&descriptors).is_none() => false,
        _ => return None,
    };
    let n = r.count()?;
    let mut fetched = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.text()?;
        let bytes = r.field()?.to_vec();
        fetched.push((id, bytes));
    }
    let invitation = if says_invitation {
        r.invitation()?
    } else {
        None
    };
    if !r.0.is_empty() {
        return None;
    }
    Some(Body {
        structure: descriptors,
        parts: fetched,
        invitation,
    })
}

#[cfg(test)]
mod tests;
