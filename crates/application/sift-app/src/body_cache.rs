//! NFR-14 and D-102 — the body cache: what an open fetched, kept under a byte budget.
//!
//! # What an entry is
//!
//! One row per message in the account's store (schema version 5): the provider's description
//! of the message's parts, the bytes of the parts the open actually fetched, what the two cost
//! against the budget, when the message was last opened, and D-102's *retired* mark. **Never an
//! attachment** — the open fetches the chosen body part and nothing else, so nothing else is
//! here to keep.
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

/// The format of the two encoded columns. An entry in another is a miss, and is dropped.
const FORMAT: u8 = 1;

/// A cached body: the message's structure, and the parts its open fetched.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Body {
    pub structure: Vec<PartDescriptor>,
    /// `(part identifier, bytes)`, for the parts an open asked the provider for.
    pub parts: Vec<(String, Vec<u8>)>,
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

/// Keep a message's structure and fetched parts, opened now. Replaces what was there.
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
    structure: &[PartDescriptor],
    parts: &[(String, Vec<u8>)],
    now_millis: u64,
) -> Result<u64, String> {
    write(
        store,
        message,
        structure,
        parts,
        now_millis,
        Some(now_millis),
    )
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
    structure: &[PartDescriptor],
    parts: &[(String, Vec<u8>)],
    now_millis: u64,
) -> Result<u64, String> {
    write(store, message, structure, parts, now_millis, None)
}

/// `opened_millis` of zero is "never opened": no wall clock reads zero for an open.
fn write(
    store: &Connection,
    message: LocalId,
    structure: &[PartDescriptor],
    parts: &[(String, Vec<u8>)],
    now_millis: u64,
    opened_millis: Option<u64>,
) -> Result<u64, String> {
    let structure = encode_structure(structure);
    let parts = encode_parts(parts);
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

    /// The body cache's `put`: keep a message's structure and the parts its open fetched.
    ///
    /// A put that takes the cache past its budget runs a pass, sparing the message just put.
    ///
    /// # Errors
    /// No account holds the message, or the store refused the write.
    pub fn cache_body(
        &mut self,
        message: LocalId,
        structure: &[PartDescriptor],
        parts: &[(String, Vec<u8>)],
    ) -> Result<(), String> {
        let now = self.clock.wall_millis();
        let owner = self
            .owner_of_stored(message)
            .ok_or("no account holds this message")?;
        let account = self.accounts.get(&owner).ok_or("the account vanished")?;
        put(&account.store.store, message, structure, parts, now)?;
        if self.body_cache_live().1 > self.body_cache_budget().0 {
            self.tend_bodies(Some(message));
        }
        Ok(())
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

fn encode_parts(parts: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![FORMAT];
    out.extend_from_slice(&(parts.len() as u64).to_le_bytes());
    for (id, bytes) in parts {
        field(&mut out, id.as_bytes());
        field(&mut out, bytes);
    }
    out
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
    if r.byte()? != FORMAT {
        return None;
    }
    let n = r.count()?;
    let mut fetched = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.text()?;
        let bytes = r.field()?.to_vec();
        fetched.push((id, bytes));
    }
    if !r.0.is_empty() {
        return None;
    }
    Some(Body {
        structure: descriptors,
        parts: fetched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(message: u128, bytes: u64, opened: u64) -> Entry {
        Entry {
            message,
            bytes,
            last_used_millis: opened,
            retired: false,
            has_queued_intent: false,
            is_open_in_a_reader: false,
        }
    }

    fn body(text: &str) -> Body {
        Body {
            structure: vec![
                PartDescriptor {
                    id: "1".to_owned(),
                    media_type: "text/html".to_owned(),
                    filename: None,
                    size: text.len() as u64,
                },
                PartDescriptor {
                    id: "2".to_owned(),
                    media_type: "application/pdf".to_owned(),
                    filename: Some("minutes.pdf".to_owned()),
                    size: 40 << 20,
                },
            ],
            parts: vec![("1".to_owned(), text.as_bytes().to_vec())],
        }
    }

    #[test]
    fn an_entry_reads_back_as_it_was_written() {
        let b = body("<p>hello</p>");
        let decoded = decode(&encode_structure(&b.structure), &encode_parts(&b.parts));
        assert_eq!(decoded, Some(b));
    }

    #[test]
    fn a_damaged_entry_is_a_miss_and_never_a_panic() {
        let b = body("<p>hello</p>");
        let structure = encode_structure(&b.structure);
        let parts = encode_parts(&b.parts);
        for cut in 0..structure.len() {
            assert_eq!(decode(&structure[..cut], &parts), None, "cut at {cut}");
        }
        for cut in 0..parts.len() {
            assert_eq!(decode(&structure, &parts[..cut]), None, "cut at {cut}");
        }
        // A count claiming more items than there are bytes is refused before any allocation.
        let mut lying = vec![FORMAT];
        lying.extend_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(decode(&lying, &parts), None);
        assert_eq!(decode(&structure, &[FORMAT + 1]), None, "another format");
    }

    /// NFR-14: over budget, a pass ends at or under the budget — at the low-water mark — with
    /// nothing spared.
    #[test]
    fn the_budget_is_honoured() {
        let entries: Vec<Entry> = (1..=20).map(|i| entry(i, 100, i as u64)).collect();
        let pass = plan(&entries, 1_000, 0);
        let left: u64 = 2_000 - pass.freed_bytes;
        assert!(left <= 900, "left {left} bytes against a 1000 budget");
        assert_eq!(pass.over_budget_by, 0);
        // And under budget nothing at all is taken.
        assert!(plan(&entries, 2_000, 0).evicted.is_empty());
    }

    /// D-102: retired entries go first, even ahead of ones opened longer ago.
    #[test]
    fn retired_entries_are_evicted_first() {
        let mut entries: Vec<Entry> = (1..=10).map(|i| entry(i, 100, i as u64)).collect();
        entries[9].retired = true;
        entries[8].retired = true;
        let pass = plan(&entries, 900, 0);
        assert_eq!(&pass.evicted[..2], &[9, 10], "{pass:?}");
    }

    /// Then least recently opened, in that order.
    #[test]
    fn the_rest_go_least_recently_opened_first() {
        let entries = [entry(1, 100, 30), entry(2, 100, 10), entry(3, 100, 20)];
        let pass = plan(&entries, 150, 0);
        assert_eq!(pass.evicted, vec![2, 3], "{pass:?}");
    }

    /// The open message and a message with a queued intent are never evicted, and the
    /// overshoot they cause is a number.
    #[test]
    fn open_and_queued_messages_are_spared() {
        let mut open = entry(1, 500, 0);
        open.is_open_in_a_reader = true;
        let mut queued = entry(2, 500, 1);
        queued.has_queued_intent = true;
        queued.retired = true;
        let entries = [open, queued, entry(3, 500, 99)];
        let pass = plan(&entries, 600, 0);
        assert_eq!(pass.evicted, vec![3]);
        assert_eq!(pass.over_budget_by, 400);
        // Age spares them too.
        assert_eq!(plan(&entries, u64::MAX, 1_000).evicted, vec![3]);
    }

    /// "Whichever binds first": far under the byte budget, the age cutoff still evicts.
    #[test]
    fn age_binds_on_its_own() {
        let entries = [entry(1, 10, 5), entry(2, 10, 5_000)];
        assert_eq!(plan(&entries, u64::MAX, 1_000).evicted, vec![1]);
    }

    /// D-73: a prefetched entry nobody opened goes before anything somebody did, and ages from
    /// when it was stored rather than from a last use it never had.
    #[test]
    fn an_unopened_prefetch_goes_first_and_ages_from_its_store() {
        let opened = (entry(1, 100, 100), 100);
        let prefetched = (entry(2, 100, 0), 200);
        let pass = plan_aged(&[opened.clone(), prefetched.clone()], 150, 0);
        assert_eq!(pass.evicted, vec![2], "{pass:?}");
        let pass = plan_aged(&[opened, prefetched], u64::MAX, 150);
        assert_eq!(pass.evicted, vec![1], "{pass:?}");
    }

    // ── Through the application ──────────────────────────────────────────────────────────

    /// Every message the recorded corpus holds that opens, after a sync.
    fn opened(app: &mut App) -> Vec<LocalId> {
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        listed
            .iter()
            .map(|(m, _)| *m)
            .filter(|m| app.open_document(*m, false, false).is_ok())
            .collect()
    }

    fn store(app: &mut App) -> &Connection {
        &app.account("mail").expect("open").store.store
    }

    fn cached(app: &mut App) -> Vec<LocalId> {
        let mut stmt = store(app)
            .prepare("SELECT message_id FROM body_cache ORDER BY message_id")
            .expect("prepare");
        stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))
            .expect("query")
            .map(|k| LocalId::from_bytes(k.expect("row").try_into().expect("16 bytes")))
            .collect()
    }

    /// Claim `bytes` for one entry, so a test can put the cache over a real budget without
    /// writing gigabytes.
    fn weigh(app: &mut App, message: LocalId, bytes: u64, opened: u64) {
        store(app)
            .execute(
                "UPDATE body_cache SET bytes = ?2, opened_millis = ?3 WHERE message_id = ?1",
                rusqlite::params![message.to_bytes().to_vec(), millis(bytes), millis(opened)],
            )
            .expect("weighed");
    }

    #[test]
    fn an_open_is_kept_and_the_next_open_asks_the_provider_nothing() {
        let mut app = App::new();
        let ids = opened(&mut app);
        let id = *ids.first().expect("the corpus has a message that opens");
        assert_eq!(cached(&mut app), {
            let mut all = ids.clone();
            all.sort();
            all
        });
        let first = app.open_document(id, false, false).expect("opened").html;

        // With no provider behind the account at all, the cached body still opens: FR-12.
        app.account("mail").expect("open").adapter = None;
        let again = app
            .open_document(id, false, false)
            .expect("served from the cache");
        assert_eq!(again.html.len(), first.len());

        let report = app.body_cache_report();
        assert_eq!(report.name, NAME);
        assert_eq!(report.entries, ids.len() as u64);
        assert!(report.live_bytes > 0, "the live size is reported");
        assert!(report.is_bounded() && report.within_budget());
        assert!(
            report.hits >= 2 && report.misses >= ids.len() as u64,
            "{report:?}"
        );
    }

    #[test]
    fn a_message_held_only_in_archive_or_trash_is_retired_and_goes_first() {
        let mut app = App::new();
        let ids = opened(&mut app);
        assert!(ids.len() >= 2, "the corpus has two messages that open");
        let (archived, kept) = (ids[0], ids[1]);
        let s = store(&mut app);
        s.execute(
            "INSERT INTO folder (remote_id, special_use, display_name) VALUES ('arc', ?1, 'A')",
            [sift_sync::ingest::special_use_name(SpecialUse::Archive)],
        )
        .expect("folder");
        s.execute(
            "DELETE FROM message_location WHERE message_id = ?1",
            [archived.to_bytes().to_vec()],
        )
        .expect("moved out");
        s.execute(
            "INSERT INTO message_location (message_id, folder_id)
             SELECT ?1, id FROM folder WHERE remote_id = 'arc'",
            [archived.to_bytes().to_vec()],
        )
        .expect("moved in");

        // Archived most recently opened, so least-recently-used alone would keep it. Two
        // gigabytes apiece against the default two: over budget, and one must go.
        // Inside the age budget throughout, so only bytes bind.
        let gib = 1 << 30;
        let now = app.clock.wall_millis();
        for id in &ids {
            weigh(&mut app, *id, 0, now);
        }
        weigh(&mut app, archived, gib, now);
        weigh(&mut app, kept, gib + 1, now - 1);

        let tended = app.tend_body_cache();
        assert_eq!(tended.evicted, 1, "{tended:?}");
        let left = cached(&mut app);
        assert!(!left.contains(&archived), "the retired entry was kept");
        assert!(left.contains(&kept));
        let retired: i64 = store(&mut app)
            .query_row(
                "SELECT count(*) FROM body_cache WHERE retired = 1",
                [],
                |r| r.get(0),
            )
            .expect("count");
        assert_eq!(retired, 0, "only the archived message was retired");
        assert_eq!(app.body_cache_report().evictions, 1);
    }

    #[test]
    fn the_open_message_survives_a_pass_that_takes_everything_else() {
        let mut app = App::new();
        let ids = opened(&mut app);
        let open = *ids.last().expect("a message");
        app.open_message = Some(open);
        let now = app.clock.wall_millis();
        // Every entry over the age cutoff: all of them expire, but the one in the reader.
        for id in &ids {
            weigh(&mut app, *id, 10, now.saturating_sub(365 * DAY_MILLIS));
        }
        let tended = app.tend_body_cache();
        assert_eq!(tended.evicted, ids.len() - 1, "{tended:?}");
        assert_eq!(cached(&mut app), vec![open]);
        // Evicted is "not cached", and the next open fetches it again.
        app.open_message = None;
        let other = ids[0];
        if other != open {
            app.open_document(other, false, false).expect("refetched");
            assert!(cached(&mut app).contains(&other));
        }
    }
}
