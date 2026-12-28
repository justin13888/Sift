//! A list read in bounded steps, so no reader holds the application for a whole mailbox (D-152).
//!
//! One statement that fills a window is not bounded by the window. A folder whose messages are
//! old, or few, is found by passing every newer message first, and a `LIMIT` counts what was
//! found rather than what was passed. So the walk counts what it **passes**: each step takes
//! the next entries of D-55's order after the last one it saw, keeps those that are in the
//! list, and returns. Between two steps the caller lets go of the application.
//!
//! The order index holds the received time and the identity, so passing an entry reads no
//! message row. The rows themselves are read afterwards, for the window alone — [`rows_of`].

use rusqlite::types::Value;
use sift_foundation::identity::LocalId;
use sift_foundation::shell_loop::assert_off;
use sift_mutations::queue::Overlay;

use super::{COLUMNS, IN_THE_BIN, MessageRow, View, read_as};
use crate::OpenAccount;
use crate::budget::Budget;
use crate::pending::Pending;

/// Which of an account's messages a list holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed {
    /// Every message.
    All,
    /// One folder's — [`super::folder_rows`] says what that means.
    Folder(i64),
    /// Those carrying one tag, by the name a gesture takes — [`super::tag_rows`].
    Tag(String),
}

impl Listed {
    /// The predicate over `m` that admits a message, and the one value it binds, as `?1`.
    fn predicate(&self) -> (String, Value) {
        match self {
            Self::All => ("?1 IS NULL".to_owned(), Value::Null),
            Self::Folder(folder) => (
                "EXISTS (SELECT 1 FROM message_location l
                         WHERE l.message_id = m.id AND l.folder_id = ?1)"
                    .to_owned(),
                (*folder).into(),
            ),
            Self::Tag(tag) => (
                format!(
                    "EXISTS (SELECT 1 FROM message_tag mt
                             WHERE mt.message_id = m.id
                               AND mt.tag_id = (SELECT t.id FROM tag t WHERE t.name = ?1))
                     AND NOT {IN_THE_BIN}"
                ),
                sift_foundation::normalize::for_display(tag)
                    .as_str()
                    .to_owned()
                    .into(),
            ),
        }
    }

    /// The messages that could be in the list, from an index of its own: at most `?2` of them.
    /// `None` where every message could be.
    const fn named(&self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Folder(_) => {
                Some("SELECT message_id FROM message_location WHERE folder_id = ?1 LIMIT ?2")
            }
            Self::Tag(_) => Some(
                "SELECT message_id FROM message_tag
                 WHERE tag_id = (SELECT id FROM tag WHERE name = ?1) LIMIT ?2",
            ),
        }
    }

    const fn view(&self) -> View {
        match self {
            Self::All | Self::Folder(_) => View::List,
            Self::Tag(_) => View::Thread,
        }
    }
}

/// Where one message stands in D-55's order: received time, then identity, newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub received_millis: i64,
    pub id: LocalId,
}

/// The first `limit` places of one account's list, found a step at a time.
///
/// What is pending is not consulted here. A row the overlay hides still takes its place, as it
/// does in every other list, and [`rows_of`] leaves it out.
#[derive(Debug)]
pub struct Walk {
    listed: Listed,
    limit: usize,
    /// The last entry passed; the next step starts after it.
    after: Option<Place>,
    /// Whether the list's own index has been asked if it names few enough to take at once.
    asked: bool,
    /// The whole list, where that is few enough, of which these have not been placed yet.
    few: Option<Vec<LocalId>>,
    found: Vec<Place>,
    done: bool,
}

impl Walk {
    #[must_use]
    pub fn new(listed: Listed, limit: u32) -> Self {
        Self {
            listed,
            limit: limit as usize,
            after: None,
            asked: false,
            few: None,
            found: Vec::new(),
            done: limit == 0,
        }
    }

    #[must_use]
    pub const fn is_done(&self) -> bool {
        self.done
    }

    /// What it found, newest first.
    #[must_use]
    pub fn into_places(self) -> Vec<Place> {
        self.found
    }

    /// Pass at most `rows` entries of the order, and fewer where they are slow to read, and
    /// keep those that are in the list.
    ///
    /// # Errors
    /// The store could not be read.
    pub fn step(&mut self, account: &OpenAccount, rows: u32) -> Result<(), String> {
        assert_off("a message list's store read");
        if self.done {
            return Ok(());
        }
        let rows = rows.max(1);
        let mut budget = Budget::of(rows);
        if !self.asked {
            self.asked = true;
            self.few = self.name_all(account, rows)?;
        }
        while !self.done
            && let Some(some) = budget.take()
        {
            match self.few.take() {
                Some(few) => self.place(account, few, some)?,
                None => self.pass(account, some)?,
            }
        }
        Ok(())
    }

    /// Pass the next `rows` entries of the order.
    fn pass(&mut self, account: &OpenAccount, rows: u32) -> Result<(), String> {
        let passing = match self.listed {
            // Nothing is passed over, so nothing past the window is worth reading.
            Listed::All => rows.min(
                u32::try_from(self.limit.saturating_sub(self.found.len())).unwrap_or(u32::MAX),
            ),
            Listed::Folder(_) | Listed::Tag(_) => rows,
        };
        let (predicate, value) = self.listed.predicate();
        let from = if self.after.is_some() {
            "WHERE (received_at_millis, id) < (?3, ?4)"
        } else {
            ""
        };
        let mut stmt = account
            .store
            .store
            .prepare_cached(&format!(
                "SELECT m.id, m.at, {predicate} FROM (
                     SELECT id, received_at_millis AS at FROM message {from}
                     ORDER BY received_at_millis DESC, id DESC LIMIT ?2) m"
            ))
            .map_err(|e| e.to_string())?;
        let mut values = vec![value, i64::from(passing).into()];
        if let Some(after) = self.after {
            values.push(after.received_millis.into());
            values.push(after.id.to_bytes().to_vec().into());
        }
        let passed = stmt
            .query_map(rusqlite::params_from_iter(values), |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        self.done = passed.len() < passing as usize;
        for (key, received_millis, listed) in passed {
            let place = Place {
                received_millis,
                id: identity(&key)?,
            };
            self.after = Some(place);
            if listed {
                self.found.push(place);
                if self.found.len() >= self.limit {
                    self.done = true;
                    break;
                }
            }
        }
        Ok(())
    }

    /// The whole list, where its own index names at most `rows` messages. Passing a mailbox to
    /// find the forty messages of an old folder is the walk's worst case, and the index that
    /// says there are forty can say which.
    fn name_all(&self, account: &OpenAccount, rows: u32) -> Result<Option<Vec<LocalId>>, String> {
        let Some(named) = self.listed.named() else {
            return Ok(None);
        };
        let (_, value) = self.listed.predicate();
        let keys = account
            .store
            .store
            .prepare_cached(named)
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![value, i64::from(rows) + 1], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if keys.len() > rows as usize {
            return Ok(None);
        }
        keys.iter()
            .map(|key| identity(key))
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// Find where `rows` of the `few` stand, and leave the rest for later.
    fn place(
        &mut self,
        account: &OpenAccount,
        mut few: Vec<LocalId>,
        rows: u32,
    ) -> Result<(), String> {
        let some = few.split_off(few.len().saturating_sub(rows as usize));
        let (predicate, value) = self.listed.predicate();
        let ids: Vec<String> = some.iter().map(literal).collect();
        let mut stmt = account
            .store
            .store
            .prepare(&format!(
                "SELECT m.id, m.received_at_millis FROM message m
                 WHERE m.id IN ({}) AND {predicate}",
                ids.join(", ")
            ))
            .map_err(|e| e.to_string())?;
        let placed = stmt
            .query_map([value], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in placed {
            let (key, received_millis) = row.map_err(|e| e.to_string())?;
            self.found.push(Place {
                received_millis,
                id: identity(&key)?,
            });
        }
        self.done = few.is_empty();
        self.few = Some(few);
        if self.done {
            self.found.sort_unstable_by(|a, b| b.cmp(a));
            self.found.truncate(self.limit);
        }
        Ok(())
    }

    /// Walk to the end in steps of `rows`, for a caller with nobody to let in between them.
    pub(super) fn finish(mut self, account: &OpenAccount, rows: u32) -> Result<Vec<Place>, String> {
        while !self.done {
            self.step(account, rows)?;
        }
        Ok(self.found)
    }
}

/// The rows of `ids` that are in the list now and that the overlay leaves in view (D-51), in
/// no order.
///
/// **Asked again of the store as it is**, not taken from the walk that found them: a message
/// moved or deleted since is not in the list, whatever a step before that saw.
///
/// `pending` is the caller's to keep, so that one asking many times goes through what is
/// pending once and not at every ask (L-59).
///
/// # Errors
/// The store could not be read.
pub fn rows_of(
    account: &OpenAccount,
    pending: &mut Pending,
    listed: &Listed,
    ids: &[LocalId],
) -> Result<Vec<MessageRow>, String> {
    rows_through(account, pending.overlay(account), listed, ids)
}

/// [`rows_of`], through an overlay the caller has already borrowed.
pub(crate) fn rows_through(
    account: &OpenAccount,
    overlay: &Overlay,
    listed: &Listed,
    ids: &[LocalId],
) -> Result<Vec<MessageRow>, String> {
    use sift_mutations::intent::Intent;
    assert_off("a message list's store read");
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let (predicate, value) = listed.predicate();
    // Our identities, not the user's text, so literals rather than one parameter each.
    let ids: Vec<String> = ids.iter().map(literal).collect();
    let mut rows = read_as(
        account,
        overlay,
        &format!(
            "{COLUMNS} WHERE m.id IN ({}) AND {predicate}",
            ids.join(", ")
        ),
        [value],
        listed.view(),
    )?;
    if let Listed::Tag(tag) = listed {
        rows.retain(|row| {
            let last = overlay
                .for_message(row.id)
                .iter()
                .rev()
                .find_map(|i| match i {
                    Intent::AddTag { name } if name == tag => Some(true),
                    Intent::RemoveTag { name } if name == tag => Some(false),
                    _ => None,
                });
            last != Some(false)
        });
    }
    Ok(rows)
}

/// D-55's order over rows.
pub fn newest_first(a: &MessageRow, b: &MessageRow) -> core::cmp::Ordering {
    b.received_millis
        .cmp(&a.received_millis)
        .then_with(|| b.id.cmp(&a.id))
}

/// `id` as a statement's literal.
pub(crate) fn literal(id: &LocalId) -> String {
    let hex: String = id.to_bytes().iter().map(|b| format!("{b:02X}")).collect();
    format!("X'{hex}'")
}

/// The identity a key column holds.
pub(crate) fn identity(key: &[u8]) -> Result<LocalId, String> {
    let bytes: [u8; 16] = key.try_into().map_err(|_| "identity is not 16 bytes")?;
    Ok(LocalId::from_bytes(bytes))
}
