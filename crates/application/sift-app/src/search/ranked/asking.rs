//! What a ranking reads of the messages themselves: a small tier's rows, and whether one message
//! satisfies the operators.

use rusqlite::Connection;
use rusqlite::types::Value;
use sift_foundation::identity::LocalId;

use super::Predicates;
use crate::rows::literal;
use crate::search::Position;

/// The members of a tier that are looked up.
pub(super) enum Members<'a> {
    /// By the index's own identities, before anything narrowed them.
    Documents(&'a [i64]),
    /// By their messages' identities, once [`super::placing::keyed`] has named them.
    Messages(&'a [LocalId]),
}

/// Some of a small tier's rows, looked up one by one — its cost is its size.
pub(super) fn looked_up(
    store: &Connection,
    members: Members<'_>,
    predicates: &Predicates,
    from: Option<Position>,
) -> Result<Vec<(LocalId, u64)>, String> {
    // Identities of ours rather than the user's text, so literals rather than one parameter
    // each — as `matching` writes the overlay's.
    let mut sql = match members {
        Members::Documents(docs) => format!(
            "SELECT m.id, m.received_at_millis
             FROM message_text_key k JOIN message m ON m.id = k.message_id
             WHERE k.docid IN ({})",
            docs.iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Members::Messages(ids) => format!(
            "SELECT m.id, m.received_at_millis FROM message m WHERE m.id IN ({})",
            ids.iter().map(literal).collect::<Vec<_>>().join(", ")
        ),
    };
    let mut values = predicates.values.clone();
    for clause in &predicates.clauses {
        sql.push_str(" AND ");
        sql.push_str(clause);
    }
    if let Some(from) = from {
        sql.push_str(" AND (m.received_at_millis, m.id) < (?, ?)");
        values.push(
            i64::try_from(from.received_millis)
                .unwrap_or(i64::MAX)
                .into(),
        );
        values.push(from.message.to_bytes().to_vec().into());
    }
    let mut stmt = store.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values), |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut kept = Vec::new();
    for row in rows {
        let (key, received) = row.map_err(|e| e.to_string())?;
        kept.push((
            crate::rows::identity(&key)?,
            u64::try_from(received).unwrap_or(0),
        ));
    }
    Ok(kept)
}

/// The predicates, asked of one message at a time.
pub(super) struct Asker<'a> {
    stmt: Option<rusqlite::CachedStatement<'a>>,
    values: &'a [Value],
}

impl<'a> Asker<'a> {
    pub(super) fn new(store: &'a Connection, predicates: &'a Predicates) -> Result<Self, String> {
        if predicates.clauses.is_empty() {
            return Ok(Self {
                stmt: None,
                values: &predicates.values,
            });
        }
        let mut sql = "SELECT 1 FROM message m WHERE m.id = ?".to_owned();
        for clause in &predicates.clauses {
            sql.push_str(" AND ");
            sql.push_str(clause);
        }
        Ok(Self {
            stmt: Some(store.prepare_cached(&sql).map_err(|e| e.to_string())?),
            values: &predicates.values,
        })
    }

    /// Whether asking reads anything.
    pub(super) const fn reads(&self) -> bool {
        self.stmt.is_some()
    }

    pub(super) fn passes(&mut self, id: LocalId) -> Result<bool, String> {
        let Some(stmt) = self.stmt.as_mut() else {
            return Ok(true);
        };
        let mut values: Vec<Value> = Vec::with_capacity(self.values.len() + 1);
        values.push(id.to_bytes().to_vec().into());
        values.extend_from_slice(self.values);
        stmt.exists(rusqlite::params_from_iter(values))
            .map_err(|e| e.to_string())
    }
}
