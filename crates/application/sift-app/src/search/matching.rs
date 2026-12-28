//! Matching: the rows of one account that satisfy a query, in D-79's order.

use super::*;
use crate::rows::literal;

/// One account's leading messages that satisfy every term, in D-79's order, with its features
/// of each.
///
/// Terms are conjunctive, which is what a person means by typing two of them. The structured
/// operators are predicates on the rows the text terms match, applied before the cut, so
/// nothing is cut before they apply.
///
/// # Bounded per keystroke (NFR-5)
///
/// The order, the field credit and the cut are applied in the store, so the rows that leave
/// it are at most `limit` plus the messages the overlay has an opinion about — never the
/// whole mailbox, which is what a one-letter prefix or a bare `is:unread` would otherwise read.
/// A text query, and an operator query whose operators name few messages, are read without a
/// message row per match (#340) — see [`super::ranked`] and [`super::narrow`]; the rest, and a
/// provider's short list, are one statement.
/// That count is exact rather than generous: the merged order's first `limit` visible rows
/// from this account are its first `limit` rows here, except for rows the overlay hides or
/// re-reads, and every one of those is a message the overlay names.
///
/// `only` restricts the statement to the messages a provider found, which is how the terms it
/// could not evaluate are applied to what it returned (FR-21): the same predicates, over those
/// rows and no others.
///
/// `after` starts the statement past a place in D-79's order (#293): only rows that come
/// after it are returned, so the next page of a search costs what its first did rather than
/// re-reading every page before it. The order is total and the same in every account, so one
/// place is a place in each of them.
pub(super) fn matching(
    account: &OpenAccount,
    query: &Query,
    limit: u32,
    only: Option<&[LocalId]>,
    folder: Option<i64>,
    after: Option<Position>,
) -> Result<Vec<(LocalId, Features)>, String> {
    // The messages the overlay has an opinion about (D-51). Their identities are ours, not
    // the user's text, so they are written into the statement as literals rather than bound
    // one parameter each, which no parameter limit then caps.
    // Read from the overlay rather than the queue, so an applied intent still overlaying its
    // message until its delta is walked (#329) is counted with the rest.
    let pending: BTreeSet<LocalId> = account.queue.overlay().iter().map(|(m, _)| m).collect();
    let pending_literals = pending.iter().map(literal).collect::<Vec<_>>().join(", ");
    let cut = i64::from(limit).saturating_add(i64::try_from(pending.len()).unwrap_or(i64::MAX));

    let scopes = scopes(query);
    let Some(Asked {
        mut clauses,
        mut values,
        mut shape,
        sources,
    }) = asked(account, query, only, folder, &pending_literals)?
    else {
        return Ok(Vec::new());
    };

    // Which field each term matched in, for D-79 — asked of the index inside the statement,
    // and only where the order depends on it: a query with no relevance signal is ordered by
    // received time alone. Credit in a field is "any text term matched there", as D-79 reads
    // it; the preview and the body are both the text of the message.
    let relevance = query.carries_a_relevance_signal() && !scopes.is_empty();
    let mut credit_values: Vec<rusqlite::types::Value> = Vec::new();
    let mut credit = |wanted: &[Column]| -> String {
        if !relevance {
            return "0".to_owned();
        }
        let tests: Vec<String> = scopes
            .iter()
            .filter_map(|(scope, _)| {
                let columns: Vec<Column> = wanted
                    .iter()
                    .copied()
                    .filter(|c| scope.columns.contains(c))
                    .collect();
                if columns.is_empty() {
                    return None;
                }
                credit_values.push(scope.expression(&columns).into());
                Some(
                    "t.rowid IN (SELECT rowid FROM message_text WHERE message_text MATCH ?)"
                        .to_owned(),
                )
            })
            .collect();
        if tests.is_empty() {
            "0".to_owned()
        } else {
            format!("({})", tests.join(" OR "))
        }
    };
    let subject = credit(&[Column::Subject]);
    let sender = credit(&[Column::Sender]);
    let body = credit(&[Column::Snippet, Column::Body]);
    // A phrase every returned message matched is a phrase match for each of them.
    let phrase = relevance && scopes.iter().any(|(_, phrase)| *phrase);

    // `after` is a comparison on the order's own key, so it is a range rather than an offset:
    // with no text term that key is D-55's, and the received-time index serves it.
    if let (true, Some(place)) = (scopes.is_empty(), after) {
        clauses.push("(m.received_at_millis, m.id) < (?, ?)".to_owned());
        values.push(millis_value(place.received_millis));
        values.push(place.message.to_bytes().to_vec().into());
        shape.push((2, None));
    }

    // A text query's rows are read from the index's own lists rather than by joining every
    // match to its message (#340) — see `ranked`. A provider's identities are a short list
    // already, and stay one statement.
    let terms = u32::try_from(scopes.len()).unwrap_or(u32::MAX);
    if only.is_none() {
        let store = &account.store.store;
        let narrow::Narrowed {
            set: narrowed,
            applied,
        } = narrow::narrowed(store, &sources, &pending)?;
        let predicates = ranked::Predicates {
            clauses: &clauses,
            values: &values,
        };
        // What a walk over the narrowed messages must still ask: every clause no applied
        // source already answers.
        let (mut kept, mut bound) = (Vec::new(), Vec::new());
        let mut at = 0;
        for (clause, &(arity, source)) in clauses.iter().zip(&shape) {
            if !source.is_some_and(|s| applied[s]) {
                kept.push(clause.clone());
                bound.extend_from_slice(&values[at..at + arity]);
            }
            at += arity;
        }
        let asked = ranked::Predicates {
            clauses: &kept,
            values: &bound,
        };
        if scopes.is_empty() {
            // A structured query whose operators name few messages walks the order index for
            // those; one that names many is met early by the statement below.
            if let Some(narrowed) = &narrowed {
                return ranked::listed(store, &asked, narrowed, cut, after);
            }
        } else {
            let mut found = ranked::ranked(
                store,
                &scopes,
                relevance,
                &predicates,
                &ranked::Narrowing {
                    set: narrowed.as_ref(),
                    asked: &asked,
                },
                cut,
                after,
            )?;
            for (_, features) in &mut found {
                features.matched_phrase = phrase;
                // Conjunctive: every text term is present in every message returned.
                features.terms_present = terms;
                features.terms_total = terms;
            }
            return Ok(found);
        }
    }

    let filter = |sql: &mut String, first: &str| {
        for (n, clause) in clauses.iter().enumerate() {
            sql.push_str(if n == 0 { first } else { " AND " });
            sql.push_str(clause);
        }
    };
    // D-79's order within this account, and D-55's where the query carries no relevance
    // signal. The weights are `Features::score`'s field weights, doubled to stay integers;
    // everything else in that score is the same for every row this statement returns.
    let mut after_values: Vec<rusqlite::types::Value> = Vec::new();
    let sql = if scopes.is_empty() {
        let mut sql = "SELECT m.id, m.received_at_millis, 0, 0, 0 FROM message m".to_owned();
        filter(&mut sql, " WHERE ");
        sql.push_str(" ORDER BY m.received_at_millis DESC, m.id DESC LIMIT ?");
        sql
    } else {
        values.insert(0, every_scope(&scopes).into());
        // The field credit is computed in the inner statement and compared in the outer one,
        // so `after` reads the same weights the order does rather than restating them.
        let mut sql = format!(
            "SELECT id, r, s, f, b FROM (
                 SELECT m.id AS id, m.received_at_millis AS r,
                        {subject} AS s, {sender} AS f, {body} AS b
                 FROM message_text t
                 JOIN message_text_key k ON k.docid = t.rowid
                 JOIN message m ON m.id = k.message_id
                 WHERE message_text MATCH ?"
        );
        filter(&mut sql, " AND ");
        sql.push(')');
        if let Some(place) = after {
            sql.push_str(" WHERE (4 * s + 2 * f + b, r, id) < (?, ?, ?)");
            after_values.push(i64::from(place.weight).into());
            after_values.push(millis_value(place.received_millis));
            after_values.push(place.message.to_bytes().to_vec().into());
        }
        sql.push_str(" ORDER BY 4 * s + 2 * f + b DESC, r DESC, id DESC LIMIT ?");
        sql
    };
    // Positional parameters bind in the order they are written: the credit tests in the
    // projection, then the match and the predicates, then the place to start after, then the
    // cut.
    credit_values.append(&mut values);
    credit_values.append(&mut after_values);
    credit_values.push(cut.into());

    let store = &account.store.store;
    let mut stmt = store.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(credit_values), |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut found = Vec::new();
    for row in rows {
        let (key, received, subject, sender, body) = row.map_err(|e| e.to_string())?;
        let bytes: [u8; 16] = key.try_into().map_err(|_| "identity is not 16 bytes")?;
        found.push((
            LocalId::from_bytes(bytes),
            Features {
                matched_subject: subject,
                matched_sender: sender,
                matched_body: body,
                matched_phrase: phrase,
                // Conjunctive: every text term is present in every message returned.
                terms_present: terms,
                terms_total: terms,
                received_millis: u64::try_from(received).unwrap_or(0),
            },
        ));
    }
    Ok(found)
}

/// The text a query asks the index for, and whether each is a quoted phrase. A term of
/// punctuation alone asks nothing, and is not among them.
pub(super) fn scopes(query: &Query) -> Vec<(TextScope<'_>, bool)> {
    query
        .terms
        .iter()
        .filter_map(|t| {
            t.text_scope()
                .map(|scope| (scope, matches!(t, Term::Phrase(_))))
        })
        .filter(|(scope, _)| !scope.is_empty())
        .collect()
}

/// The match expression for a message satisfying every one of `scopes`.
pub(super) fn every_scope(scopes: &[(TextScope<'_>, bool)]) -> String {
    scopes
        .iter()
        .map(|(scope, _)| format!("({})", scope.expression(scope.columns)))
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// What a query's structured operators ask of a message, as a statement asks it.
pub(super) struct Asked {
    /// Predicates over the message aliased `m`.
    pub clauses: Vec<String>,
    /// Their positional values, in order.
    pub values: Vec<rusqlite::types::Value>,
    /// Per clause: how many of `values` it binds, and which of `sources` names exactly the
    /// messages it admits, where one does — so a walk over that source's messages need not ask
    /// it again.
    pub shape: Vec<(usize, Option<usize>)>,
    /// The operators that name their messages from an index of their own (#340).
    pub sources: Vec<narrow::Source>,
}

/// `query`'s structured operators, and the scope beside them, as predicates. `None` where
/// nothing in the account can satisfy them. `pending` is the messages the overlay names, as a
/// statement's literals.
pub(super) fn asked(
    account: &OpenAccount,
    query: &Query,
    only: Option<&[LocalId]>,
    folder: Option<i64>,
    pending: &str,
) -> Result<Option<Asked>, String> {
    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    // The operators that name their messages from an index of their own (#340).
    let mut sources: Vec<narrow::Source> = Vec::new();
    // Per clause: how many of `values` it binds, and the source above that names exactly the
    // messages it admits, where one does — so a walk over that source's messages need not ask
    // it again.
    let mut shape: Vec<(usize, Option<usize>)> = Vec::new();
    // Our identities, not the user's text, so literals rather than parameters — as above.
    if let Some(only) = only {
        if only.is_empty() {
            return Ok(None);
        }
        clauses.push(format!(
            "m.id IN ({})",
            only.iter().map(literal).collect::<Vec<_>>().join(", ")
        ));
        shape.push((0, None));
    }
    // FR-20's folder scope (#196). D-83's local identity, an integer of ours, so a literal
    // like the identities above rather than a parameter.
    if let Some(folder) = folder {
        shape.push((0, Some(sources.len())));
        sources.push(narrow::Source::Folders(vec![folder]));
        clauses.push(format!(
            "EXISTS (SELECT 1 FROM message_location l
                     WHERE l.message_id = m.id AND l.folder_id = {folder})"
        ));
    }
    for term in &query.terms {
        match term {
            Term::Before(millis) => {
                clauses.push("m.received_at_millis < ?".to_owned());
                values.push(millis_value(*millis));
                shape.push((1, None));
            }
            Term::After(millis) => {
                clauses.push("m.received_at_millis > ?".to_owned());
                values.push(millis_value(*millis));
                shape.push((1, None));
            }
            Term::HasAttachment(want) => {
                clauses.push("m.has_attachments = ?".to_owned());
                values.push(i64::from(*want).into());
                shape.push((1, None));
            }
            // FR-5: a folder is matched on its semantic use *or* its display name. The
            // semantic one means the same thing in every locale.
            //
            // The folders are named first, from the account's handful of them, so the clause
            // is a probe of the location key rather than a join per row — and a name no folder
            // has, which is every keystroke of `in:` before the name is finished, answers
            // nothing without walking the mailbox to find so (#340).
            Term::Location(name) => {
                let folders = located(&account.store.store, name)?;
                if folders.is_empty() {
                    return Ok(None);
                }
                let list = folders
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                clauses.push(format!(
                    "EXISTS (SELECT 1 FROM message_location l
                             WHERE l.message_id = m.id AND l.folder_id IN ({list}))"
                ));
                shape.push((0, Some(sources.len())));
                sources.push(narrow::Source::Folders(folders));
            }
            // Read state is the overlay's as much as the server's. The server's answer is
            // asked here, and a message the overlay names is let through whatever the server
            // says, so the row the user sees decides it — see `seen_as_asked`.
            Term::Unread(want) => {
                // The unread messages and the overlay's, exactly what the clause admits.
                shape.push((1, want.then_some(sources.len())));
                if *want {
                    sources.push(narrow::Source::Unread);
                }
                clauses.push(format!(
                    "(((m.flags & {read}) = 0) = ? OR m.id IN ({pending}))",
                    read = sift_store::flags::READ
                ));
                values.push(i64::from(*want).into());
            }
            Term::Word(_)
            | Term::Phrase(_)
            | Term::Sender(_)
            | Term::Recipient(_)
            | Term::Subject(_)
            | Term::Unknown(_) => {}
        }
    }
    Ok(Some(Asked {
        clauses,
        values,
        shape,
        sources,
    }))
}

/// The folders `name` names in this account — FR-5's semantic use or display name — as a list
/// of D-83's local identities. Empty where none does.
fn located(store: &rusqlite::Connection, name: &str) -> Result<Vec<i64>, String> {
    let mut stmt = store
        .prepare_cached(
            "SELECT id FROM folder
             WHERE lower(special_use) = lower(?1) OR lower(display_name) = lower(?1)",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map([name], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn millis_value(millis: u64) -> rusqlite::types::Value {
    i64::try_from(millis).unwrap_or(i64::MAX).into()
}

/// Whether the row the user sees satisfies the operators the overlay has an opinion about.
///
/// `is:unread` is decided here rather than in the statement, because the base row is the
/// server's and the overlay is the user's: a message they marked read a moment ago is not
/// unread, whatever the server has yet to hear.
pub(super) fn seen_as_asked(query: &Query, row: &MessageRow) -> bool {
    query.terms.iter().all(|term| match term {
        Term::Unread(want) => row.unread == *want,
        _ => true,
    })
}
