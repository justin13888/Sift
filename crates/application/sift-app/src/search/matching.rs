//! Matching: the rows of one account that satisfy a query, in D-79's order.

use super::*;
use crate::budget::Passing;
use crate::rows::literal;

/// One account's leading messages that satisfy every term, in D-79's order, with its features
/// of each, being found a step at a time (D-158).
///
/// Terms are conjunctive, which is what a person means by typing two of them. The structured
/// operators are predicates on the rows the text terms match, applied before the cut, so
/// nothing is cut before they apply.
///
/// # Bounded per keystroke (NFR-5)
///
/// The order, the field credit and the cut are applied before a row is read, so what is kept is
/// at most the cut plus the messages the overlay has an opinion about — never the whole mailbox,
/// which is what a one-letter prefix or a bare `is:unread` would otherwise read. A text query, and
/// an operator query whose operators name few messages, are read without a message row per match
/// (#340) — see [`super::ranked`] and [`super::narrow`]; the rest walk D-55's order and ask each
/// message in it, which a common operator ends early.
/// That count is exact rather than generous: the merged order's first visible rows from this
/// account are its first rows here, except for rows the overlay hides or re-reads, and every one
/// of those is a message the overlay names.
///
/// # What is asked again
///
/// The application is let go of between steps, and the store changes meanwhile. A document number
/// is the one thing kept across steps that a later message can take over, so a message that arrived
/// since the search began is never among what is found. Where anything was written since, the text
/// and the operators are both asked again before a row is shown — [`still_matching`] and
/// [`still_asked`].
pub(super) struct Matching {
    /// The messages this account held when the search began are no later than this one.
    upto: LocalId,
    /// How much had been written to the store then.
    pub written: u64,
    /// How many rows are asked for: one that finds this many may have more.
    want: usize,
    /// What every returned message matched, for D-79: whether a phrase, and how many terms.
    phrase: bool,
    terms: u32,
    stage: Stage,
}

/// One account's matches, and where they were cut.
#[derive(Default)]
pub(super) struct Matched {
    pub rows: Vec<(LocalId, Features)>,
    /// The place of the last row found, where as many were found as were asked for: what comes
    /// after it has not been looked at.
    pub cut: Option<Position>,
}

enum Stage {
    /// What the operators name from indexes of their own.
    Narrowing {
        listing: narrow::Listing,
        predicates: ranked::Predicates,
        shape: Vec<(usize, Option<usize>)>,
        then: Then,
    },
    Ranking(ranked::Ranking),
    Asking(Asking),
    Done,
}

/// What follows the narrowing.
struct Then {
    /// The text to match, where the query has any.
    weighing: Option<weigh::Weighing>,
    after: Option<Position>,
    /// The received times the query's dates leave.
    dates: (i64, i64),
}

/// A structured query whose operators name too many messages to list: D-55's order, asking each
/// message in it. A common operator fills the cut early.
struct Asking {
    predicates: ranked::Predicates,
    /// The entry after which the next step starts, and the received time the walk ends at.
    place: (i64, Vec<u8>),
    over: i64,
    rows: Vec<(LocalId, u64)>,
}

impl Matching {
    /// Start matching `query` in `account`, for the leading `limit` rows after `after` in D-79's
    /// order (#293), which is total and the same in every account. `upto` leaves out what arrived
    /// later than it. `None` where nothing in the account can match.
    pub(super) fn begin(
        account: &OpenAccount,
        query: &Query,
        folder: Option<i64>,
        after: Option<Position>,
        limit: u32,
        upto: Option<LocalId>,
    ) -> Result<Option<Self>, String> {
        // The messages the overlay has an opinion about (D-51). Their identities are ours, not
        // the user's text, so they are written into the statement as literals rather than bound
        // one parameter each, which no parameter limit then caps.
        // Read from the overlay rather than the queue, so an applied intent still overlaying its
        // message until its delta is walked (#329) is counted with the rest.
        let pending: BTreeSet<LocalId> = account.queue.overlay().iter().map(|(m, _)| m).collect();
        let literals = pending.iter().map(literal).collect::<Vec<_>>().join(", ");
        let want = (limit as usize).saturating_add(pending.len());
        let Some(asked) = asked(account, query, None, folder, &literals)? else {
            return Ok(None);
        };
        let scopes = scopes(query);
        // A query with no relevance signal is ordered by received time alone.
        let relevance = query.carries_a_relevance_signal() && !scopes.is_empty();
        let store = &account.store.store;
        Ok(Some(Self {
            upto: match upto {
                Some(upto) => upto,
                None => held(account)?,
            },
            written: store.total_changes(),
            want,
            phrase: relevance && scopes.iter().any(|(_, phrase)| *phrase),
            terms: u32::try_from(scopes.len()).unwrap_or(u32::MAX),
            stage: Stage::Narrowing {
                listing: narrow::Listing::new(asked.sources, pending),
                predicates: ranked::Predicates {
                    clauses: asked.clauses,
                    values: asked.values,
                },
                shape: asked.shape,
                then: Then {
                    weighing: (!scopes.is_empty())
                        .then(|| weigh::Weighing::new(&scopes, relevance)),
                    after,
                    dates: counting::dates(query),
                },
            },
        }))
    }

    /// Read some more, and answer once every match is known.
    pub(super) fn step(
        &mut self,
        account: &OpenAccount,
        rows: u32,
    ) -> Result<Option<Matched>, String> {
        let store = &account.store.store;
        let found = match &mut self.stage {
            Stage::Narrowing { listing, .. } => {
                if listing.step(store, &mut Passing::of(rows))? {
                    self.narrowed();
                }
                return Ok(None);
            }
            Stage::Ranking(ranking) => {
                if !ranking.step(store, rows)? {
                    return Ok(None);
                }
                match core::mem::replace(&mut self.stage, Stage::Done) {
                    Stage::Ranking(ranking) => ranking.into_rows(),
                    _ => Vec::new(),
                }
            }
            Stage::Asking(asking) => {
                if !asking.step(store, self.want, rows)? {
                    return Ok(None);
                }
                core::mem::take(&mut asking.rows)
                    .into_iter()
                    .map(|(id, received)| (id, ranked::featured(0, received)))
                    .collect()
            }
            Stage::Done => Vec::new(),
        };
        Ok(Some(self.matched(found)))
    }

    /// The narrowing is known: choose what reads the rows.
    fn narrowed(&mut self) {
        let Stage::Narrowing {
            listing,
            predicates,
            shape,
            then,
        } = core::mem::replace(&mut self.stage, Stage::Done)
        else {
            return;
        };
        let narrow::Narrowed { set, applied } = listing.into_narrowed();
        // What a walk over the narrowed messages must still ask: every clause no applied
        // source already answers.
        let mut asked = ranked::Predicates::default();
        let mut at = 0;
        for (clause, &(arity, source)) in predicates.clauses.iter().zip(&shape) {
            if !source.is_some_and(|s| applied[s]) {
                asked.clauses.push(clause.clone());
                asked
                    .values
                    .extend_from_slice(&predicates.values[at..at + arity]);
            }
            at += arity;
        }
        let narrowing = ranked::Narrowing { set, asked };
        self.stage = if let Some(weighing) = then.weighing {
            Stage::Ranking(ranked::Ranking::new(
                weighing, predicates, narrowing, self.want, then.after,
            ))
        } else if narrowing.set.is_some() {
            Stage::Ranking(ranked::Ranking::listed(narrowing, self.want, then.after))
        } else {
            let (over, under) = then.dates;
            let top = (under, vec![0xFF; 17]);
            let place = then.after.map_or_else(
                || top.clone(),
                |place| {
                    (
                        i64::try_from(place.received_millis).unwrap_or(i64::MAX),
                        place.message.to_bytes().to_vec(),
                    )
                },
            );
            Stage::Asking(Asking {
                predicates,
                place: place.min(top),
                over,
                rows: Vec::new(),
            })
        };
    }

    /// What was found, without what arrived since the search began, and where it was cut.
    fn matched(&self, mut rows: Vec<(LocalId, Features)>) -> Matched {
        for (_, features) in &mut rows {
            features.matched_phrase = self.phrase;
            // Conjunctive: every text term is present in every message returned.
            features.terms_present = self.terms;
            features.terms_total = self.terms;
        }
        // Before anything is left out: the cut is what was not looked past.
        let cut = rows
            .last()
            .filter(|_| rows.len() >= self.want)
            .map(|(id, features)| Position::at(*id, features));
        rows.retain(|(id, _)| *id <= self.upto);
        Matched { rows, cut }
    }
}

/// The latest message `account` can hold now, so that one written later is told apart.
///
/// An identity is minted from the clock, and later ones are never earlier within one run. Mail
/// held from a time when the clock was ahead has a later identity than any minted now, and is
/// still mail the account holds.
fn held(account: &OpenAccount) -> Result<LocalId, String> {
    let latest: Option<Vec<u8>> = account
        .store
        .store
        .query_row("SELECT max(id) FROM message", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let minted = account.ids.next();
    Ok(match latest {
        Some(key) => crate::rows::identity(&key)?.max(minted),
        None => minted,
    })
}

/// Which of `ids` match `query`'s text now. One statement, for the reason [`super::weigh`]'s are.
pub(super) fn still_matching(
    account: &OpenAccount,
    query: &Query,
    ids: &[LocalId],
) -> Result<BTreeSet<u128>, String> {
    let scopes = scopes(query);
    if scopes.is_empty() {
        return Ok(ids.iter().map(|id| id.as_u128()).collect());
    }
    let keys = account
        .store
        .store
        .prepare(&format!(
            "SELECT k.message_id FROM message_text_key k
             WHERE k.message_id IN ({})
               AND k.docid IN (SELECT rowid FROM message_text WHERE message_text MATCH ?)",
            ids.iter().map(literal).collect::<Vec<_>>().join(", ")
        ))
        .map_err(|e| e.to_string())?
        .query_map([every_scope(&scopes)], |r| r.get::<_, Vec<u8>>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    keys.iter()
        .map(|key| Ok(crate::rows::identity(key)?.as_u128()))
        .collect()
}

impl Asking {
    /// Pass some more of the order, and answer whether `want` rows are known or it ran out.
    fn step(
        &mut self,
        store: &rusqlite::Connection,
        want: usize,
        rows: u32,
    ) -> Result<bool, String> {
        if self.rows.len() >= want {
            return Ok(true);
        }
        // Asked in the projection rather than as a filter: a message that does not satisfy it is
        // still one this step passed, and the next must start after it.
        let asks = !self.predicates.clauses.is_empty();
        let satisfied = if asks {
            self.predicates.clauses.join(" AND ")
        } else {
            "1".to_owned()
        };
        let mut stmt = store
            .prepare_cached(&format!(
                "SELECT m.id, m.received_at_millis, {satisfied}
                 FROM message m INDEXED BY message_order
                 WHERE (m.received_at_millis, m.id) < (?, ?) AND m.received_at_millis > ?
                 ORDER BY m.received_at_millis DESC, m.id DESC"
            ))
            .map_err(|e| e.to_string())?;
        let mut values = self.predicates.values.clone();
        values.push(self.place.0.into());
        values.push(self.place.1.clone().into());
        values.push(self.over.into());
        let mut entries = stmt
            .query(rusqlite::params_from_iter(values))
            .map_err(|e| e.to_string())?;
        let mut passing = Passing::of(rows);
        while let Some(row) = entries.next().map_err(|e| e.to_string())? {
            let key: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
            let received: i64 = row.get(1).map_err(|e| e.to_string())?;
            if row.get::<_, bool>(2).map_err(|e| e.to_string())? {
                self.rows.push((
                    crate::rows::identity(&key)?,
                    u64::try_from(received).unwrap_or(0),
                ));
            }
            self.place = (received, key);
            if self.rows.len() >= want {
                return Ok(true);
            }
            if if asks { passing.row() } else { passing.entry() } {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Which of `ids` satisfy `query`'s operators, and the folder beside them, as the store stands
/// now — asked again of what an earlier step found.
pub(super) fn still_asked(
    account: &OpenAccount,
    query: &Query,
    folder: Option<i64>,
    overlay: &sift_mutations::queue::Overlay,
    ids: &[LocalId],
) -> Result<Vec<LocalId>, String> {
    // The read state of a message the overlay names is the user's, decided on its row.
    let marked: Vec<String> = ids
        .iter()
        .filter(|id| crate::rows::overlay_read_state(overlay.for_message(**id)).is_some())
        .map(literal)
        .collect();
    let Some(asked) = asked(account, query, Some(ids), folder, &marked.join(", "))? else {
        return Ok(Vec::new());
    };
    let keys = account
        .store
        .store
        .prepare(&format!(
            "SELECT m.id FROM message m WHERE {}",
            asked.clauses.join(" AND ")
        ))
        .map_err(|e| e.to_string())?
        .query_map(rusqlite::params_from_iter(asked.values), |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    keys.iter().map(|key| crate::rows::identity(key)).collect()
}

/// Which of the messages a provider found satisfy every term of `query`, with D-79's features of
/// each — how the terms it could not evaluate are applied to what it returned (FR-21): the same
/// predicates, over those rows and no others. A short list, so one statement.
pub(super) fn matching_only(
    account: &OpenAccount,
    query: &Query,
    only: &[LocalId],
    folder: Option<i64>,
) -> Result<Vec<(LocalId, Features)>, String> {
    let pending: Vec<String> = account
        .queue
        .overlay()
        .iter()
        .map(|(m, _)| literal(&m))
        .collect();
    let scopes = scopes(query);
    let Some(Asked {
        clauses,
        mut values,
        ..
    }) = asked(account, query, Some(only), folder, &pending.join(", "))?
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

    let terms = u32::try_from(scopes.len()).unwrap_or(u32::MAX);
    let filter = |sql: &mut String, first: &str| {
        for (n, clause) in clauses.iter().enumerate() {
            sql.push_str(if n == 0 { first } else { " AND " });
            sql.push_str(clause);
        }
    };
    let sql = if scopes.is_empty() {
        let mut sql = "SELECT m.id, m.received_at_millis, 0, 0, 0 FROM message m".to_owned();
        filter(&mut sql, " WHERE ");
        sql
    } else {
        values.insert(0, every_scope(&scopes).into());
        let mut sql = format!(
            "SELECT m.id, m.received_at_millis, {subject}, {sender}, {body}
             FROM message_text t
             JOIN message_text_key k ON k.docid = t.rowid
             JOIN message m ON m.id = k.message_id
             WHERE message_text MATCH ?"
        );
        filter(&mut sql, " AND ");
        sql
    };
    // Positional parameters bind in the order they are written: the credit tests in the
    // projection, then the match and the predicates.
    credit_values.append(&mut values);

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
