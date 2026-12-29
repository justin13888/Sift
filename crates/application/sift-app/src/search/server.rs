//! The server half of a search: which accounts are asked, with which terms, and what comes back.

use super::searching::{Assembling, Gathering, step_rows};
use super::*;
use crate::reach::noted;

/// Whether, and how, one account's server is asked about one query.
pub(super) enum Plan {
    Ask {
        /// FR-20's terms this account evaluates itself.
        terms: Vec<SearchTerm>,
        /// The rest, applied locally to what the server returns.
        local_only: Query,
    },
    /// Not asked. `Some` carries what the report must say about it; `None` is an account that
    /// could not have been asked about this query at all, whose silence is already covered by
    /// the local caveats.
    Skip(Option<String>),
}

impl App {
    /// Search every account, or one, **and ask each provider that can** — FR-21.
    ///
    /// The second half of a search, and the only one that touches the network. A shell shows
    /// [`App::search`]'s local results first and calls this afterwards, off its main loop (#49),
    /// when that report's [`Report::delegable_accounts`] is non-zero; a slow or failing provider
    /// therefore delays only its own half and never the local one.
    ///
    /// For each account whose capability covers the query and whose tier permits it, the
    /// provider is asked for at most L-32 identifiers. Those the store does not hold have their
    /// **envelopes** fetched and ingested as discovered — never a body — so every result can be
    /// opened and triaged like any other row, and the body a person then opens is indexed by
    /// D-81's first-fetch rule. Terms the provider does not evaluate are applied locally to what
    /// it returned. The server's hits join the local candidates under D-79, deduplicated to the
    /// local row where the local index already found the message, and labelled
    /// [`Source::Server`] where it did not.
    ///
    /// **The query is not retained.** It lives for this call and in the request that carries
    /// it, and nothing here writes it anywhere — privacy's *queries are not retained*.
    ///
    /// # Errors
    /// The named account does not exist, or the store refused. A provider that fails, refuses
    /// or cannot be reached is not an error: its half is skipped and the report says so.
    pub fn search_with_server(
        &mut self,
        input: &str,
        account: Option<&str>,
        limit: u32,
    ) -> Result<Report, String> {
        self.search_with_server_in(input, account, None, limit)
    }

    /// [`App::search_with_server`], narrowed to one folder of one account as
    /// [`App::search_in`] narrows the local half.
    ///
    /// **The provider is asked about the whole account and its answer is narrowed here**, to
    /// the messages the store records in that folder: FR-21's server search is declared per
    /// account, not per folder, and a hit the store does not yet place in the folder is not
    /// shown as being in it.
    ///
    /// # Errors
    /// See [`App::search_in`]. A provider that fails is not an error.
    pub fn search_with_server_in(
        &mut self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        limit: u32,
    ) -> Result<Report, String> {
        Self::search_with_server_held(self, input, account, folder, limit)
    }

    /// [`App::search_with_server_in`] through a [`Locked`], holding it only across store work
    /// — D-122, as [`App::sync_held`] does for a sync.
    ///
    /// Each account's adapter is lent to this call for its conversation, and the application
    /// is let go of for the provider's search request and for every envelope fetch, so a
    /// gesture on the shell's loop made while a server search is out waits for a store read or
    /// write rather than for a provider. It is held for the plan, for each step of the local
    /// reads and of the merge's (D-158), and for the ingest of what was found.
    ///
    /// An account whose adapter another job has out is not waited for: its half is skipped
    /// and the report says it is busy, as [`App::search_with_server_in`] has always said. An
    /// account removed while its search was out — or between its plan and its request —
    /// contributes nothing, and its half is skipped with a note rather than failing the search.
    ///
    /// # Errors
    /// As [`App::search_with_server_in`]; and the application could not be reached.
    pub fn search_with_server_held<L: Locked + ?Sized>(
        lock: &mut L,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        limit: u32,
    ) -> Result<Report, String> {
        let query = Query::parse(input);
        let scope = lock
            .with(|app| {
                let scope = app.scope(account)?;
                app.check_folder(account, folder)?;
                Ok::<_, String>(scope)
            })
            .ok_or(UNREACHABLE)??;
        let (ids, names): (Vec<AccountId>, Vec<String>) = scope.into_iter().unzip();
        // The local reads are a search's, and as long: taken in the same steps (D-158).
        let mut gathering = Gathering::new(&ids, folder, None, limit.saturating_add(1), None);
        while !lock
            .with(|app| gathering.step(app, &query, step_rows()))
            .ok_or(UNREACHABLE)??
        {}
        let mut gathered = gathering.gathered;
        let local: BTreeSet<u128> = gathered.candidates.iter().map(|c| c.message).collect();

        let mut notes = Vec::new();
        let mut failed = 0;
        let mut asked = Vec::new();
        let mut coverage = Coverage {
            bodies: true,
            attachments: true,
        };
        for name in &names {
            // An account whose ingest records attachment presence answered `has:attachment`
            // locally whether or not its server is asked or answers (#288).
            let (plan, at_ingest) = lock
                .with(|app| (app.plan(name, &query), app.records_attachments(name)))
                .ok_or(UNREACHABLE)?;
            let (terms, local_only) = match plan {
                Plan::Ask { terms, local_only } => (terms, local_only),
                Plan::Skip(note) => {
                    coverage.bodies = false;
                    coverage.attachments &= presence_known(at_ingest, None);
                    notes.extend(note);
                    continue;
                }
            };
            let evaluates_attachments = !query
                .terms
                .iter()
                .any(|t| matches!(t, Term::HasAttachment(_)))
                || terms
                    .iter()
                    .any(|t| matches!(t, SearchTerm::HasAttachment(_)));
            let (id, found) = match Self::ask(lock, name, &terms)? {
                Ok(found) => found,
                Err(note) => {
                    coverage.bodies = false;
                    coverage.attachments &= presence_known(at_ingest, None);
                    failed += 1;
                    notes.push(note);
                    continue;
                }
            };
            asked.push(id);
            coverage.attachments &= presence_known(at_ingest, Some(evaluates_attachments));
            // A term that reaches bodies and was not sent — an operator this build does not
            // know, or a phrase this server cannot quote — was matched only against what the
            // local index holds, so for it the unopened bodies were searched by nobody.
            if local_only.terms.iter().any(|t| {
                t.text_scope()
                    .is_some_and(|s| !s.is_empty() && s.columns.contains(&Column::Body))
            }) {
                coverage.bodies = false;
            }
            if found.len() >= usize::try_from(L32_SERVER_SEARCH_HITS).unwrap_or(usize::MAX) {
                notes.push(format!(
                    "`{name}`'s server returned its first {L32_SERVER_SEARCH_HITS} matches, and \
                     may hold more. A narrower search shows them."
                ));
            }
            if !local_only.terms.is_empty() {
                notes.push(format!(
                    "`{name}`'s server cannot evaluate {}, so that was applied to the messages it \
                     returned rather than to its whole mailbox.",
                    local_only
                        .terms
                        .iter()
                        .map(describe)
                        .collect::<Vec<_>>()
                        .join("; ")
                ));
            }

            let labelled = lock
                .with(|app| label(app, id, &query, &local_only, &found, &local, folder))
                .ok_or(UNREACHABLE)??;
            for (message, source, features) in labelled {
                gathered.owner.insert(message.as_u128(), id);
                gathered.candidates.push(Result_ {
                    message: message.as_u128(),
                    source,
                    features,
                    local_score: None,
                });
            }
        }

        let mut assembling = Assembling::new(&query, gathered, folder, Some(limit as usize));
        let ended = loop {
            if let Some(ended) = lock
                .with(|app| assembling.step(app, &query, step_rows()))
                .ok_or(UNREACHABLE)??
            {
                break ended;
            }
        };
        let mut report = assembling.into_report(&query, &ended);
        // NFR-52 after a write (D-102, #290): what the asked servers' hits took in may have
        // carried an account past its budget. Once the results are chosen, so that none of
        // them — the server's hits, by their nature the oldest mail and the first a pass would
        // take, or the local ones beside them — is evicted from under the list showing it.
        let shown: Vec<LocalId> = report.hits.iter().map(|h| h.row.id).collect();
        lock.with(|app| {
            for id in &asked {
                app.tend_envelopes_sparing(*id, &shown);
            }
        })
        .ok_or(UNREACHABLE)?;
        report.caveats = caveats(&query, coverage);
        report.caveats.extend(notes);
        report.delegable_accounts = 0;
        report.failed_accounts = failed;
        lock.with(|app| app.note_rebuilding(&names, &query, &mut report))
            .ok_or(UNREACHABLE)?;
        Ok(report)
    }

    /// Whether one account's server is asked about `query`, and with which terms.
    ///
    /// **Capability first, never provider** (D-12): the account's declared
    /// [`ServerSearch`](sift_provider::capability::ServerSearch) decides which terms are sent,
    /// and the rest are applied locally to what comes back. Then the policy tier — FR-21 puts
    /// server search under it — and the account's own pause (D-95).
    pub(super) fn plan(&self, name: &str, query: &Query) -> Plan {
        let Some(account) = self.accounts.get(name) else {
            return Plan::Skip(None);
        };
        let capability = account.capabilities.server_search;
        // A capability shape has no provider behind it, and never will.
        if !capability.offered()
            || (account.adapter.is_none() && crate::shape_named(&account.kind).is_ok())
        {
            return Plan::Skip(None);
        }

        let mut terms = Vec::new();
        let mut local_only = Vec::new();
        for term in &query.terms {
            // A text term of punctuation alone asks nothing locally, and is not sent either.
            if term.text_scope().is_some_and(|scope| scope.is_empty()) {
                continue;
            }
            match delegated(term) {
                Some(wire) if capability.evaluates(&wire) => terms.push(wire),
                _ => local_only.push(term.clone()),
            }
        }
        // Worth a request only if the server can say something the local index cannot: text,
        // which reaches bodies nobody opened, or attachment presence, which sync does not
        // record. A query of flags, folders and dates is a list, and the list is local.
        let reaches_further = terms.iter().any(|t| {
            matches!(
                t,
                SearchTerm::Word(_)
                    | SearchTerm::Phrase(_)
                    | SearchTerm::Sender(_)
                    | SearchTerm::Recipient(_)
                    | SearchTerm::Subject(_)
                    | SearchTerm::HasAttachment(_)
            )
        });
        if !reaches_further {
            return Plan::Skip(None);
        }

        let held = |why: &str| {
            Plan::Skip(Some(format!(
                "`{name}` was not searched on its server because {why}, so only the mail Sift \
                 already holds was searched there."
            )))
        };
        if self.is_paused(name) {
            return held("syncing is paused for it");
        }
        // The tier's own answer decides; the match only words the refusal.
        if !self.network.permits_server_search() {
            return held(match self.network {
                sift_net::tier::Tier::OfflineNoPath => "there is no network connection",
                sift_net::tier::Tier::OfflinePortal => "the network is asking you to sign in to it",
                sift_net::tier::Tier::Paused => "syncing is paused",
                _ => "the network policy forbids it",
            });
        }
        if account.needs_authentication {
            return held("it needs you to sign in again");
        }
        Plan::Ask {
            terms,
            local_only: Query { terms: local_only },
        }
    }

    /// Ask one account's provider, and bring what it found into the store.
    ///
    /// Answers the account's identity and the local identities of the messages it found, in
    /// the provider's order, or the sentence the report carries about why it could not.
    ///
    /// **The adapter is lent for the conversation** (D-122), and the application is held only
    /// for the lending, the store reads and the ingest between the round trips, and the
    /// return.
    ///
    /// # Errors
    /// The store refused, or the application could not be reached — which, unlike a
    /// provider's failure, are not something to report and carry on from.
    fn ask<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        terms: &[SearchTerm],
    ) -> Result<Result<(AccountId, Vec<LocalId>), String>, String> {
        let failed = |kind: &str| {
            format!(
                "`{name}`'s server search did not complete ({kind}), so only the mail Sift \
                 already holds was searched there."
            )
        };
        // A restored account is reconnected the way a sync reconnects it: between two held
        // steps, with the application let go of (#271), and the loan asked for again — once.
        let mut reconnected = false;
        let lent = loop {
            let begun = lock
                .with(
                    |app| -> Result<Option<Result<SearchLoan, String>>, String> {
                        // One removed since its plan was made costs its own half, not the search.
                        let Ok(account) = app.account(name) else {
                            return Ok(Some(Err(failed("the account was removed"))));
                        };
                        // A lent adapter is busy rather than missing, and reconnecting it would be
                        // a second conversation with the provider — D-122.
                        if account.lent {
                            return Ok(Some(Err(failed("it is already talking to its provider"))));
                        }
                        let batch = account.capabilities.fetch_batch_size() as usize;
                        if !reconnected && app.needs_reconnect(name) {
                            return Ok(None);
                        }
                        Ok(Some(
                            app.lend(name)
                                .map(|(id, adapter)| (id, adapter, batch))
                                .map_err(|unreached| failed(&unreached.why)),
                        ))
                    },
                )
                .ok_or(UNREACHABLE)??;
            match begun {
                Some(lent) => break lent,
                None => {
                    reconnected = true;
                    if let Err(unreached) = App::reconnect_held(lock, name)? {
                        lock.with(|app| app.stopped_at_sign_in(name, unreached.sign_in()));
                        return Ok(Err(failed(&unreached.why)));
                    }
                }
            }
        };
        let (id, adapter, batch) = match lent {
            Ok(lent) => lent,
            Err(note) => return Ok(Err(note)),
        };

        let mut answered = false;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            found(adapter.as_ref(), lock, id, batch, terms, &mut answered)
        }));
        // A body request waiting for this account is answered through the conversation already
        // open, before the adapter goes back (#258).
        if outcome.is_ok()
            && lock.serves_bodies()
            && lock.with(|app| app.bodies_pending()).unwrap_or(false)
        {
            App::serve_bodies_held(lock, Some((id, adapter.as_ref())));
        }
        // The adapter goes back before the result is examined — and before a panic travels on
        // — as it does after a sync, so an account is never left lent to a search that ended.
        lock.with(|app| {
            app.give_back(id, adapter);
            if answered {
                app.answered(id);
            }
        });
        match outcome {
            Ok(outcome) => Ok(outcome?
                .map(|local| (id, local))
                .map_err(|failure| failed(&failure))),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}

/// One search against one provider: identifiers, then envelopes for the ones not held, then
/// the local identity of each — each round trip made with `lock` let go of, and each store
/// step taken under it, finding the account by identity.
///
/// `answered` says whether the server said anything to the search itself (#404).
///
/// The inner error is why the search did not complete, in words: the provider's failure, or
/// the account removed while the search was out. The outer one is the store's.
fn found<L: Locked + ?Sized>(
    adapter: &dyn ErasedAdapter,
    lock: &mut L,
    id: AccountId,
    batch: usize,
    terms: &[SearchTerm],
    answered: &mut bool,
) -> Result<Result<Vec<LocalId>, String>, String> {
    const REMOVED: &str = "the account was removed";
    let bound = usize::try_from(L32_SERVER_SEARCH_HITS).unwrap_or(usize::MAX);
    let remote = match noted(answered, adapter, |a| {
        ErasedAdapter::search(a, terms, bound)
    }) {
        Ok(ids) => ids,
        Err(e) => return Ok(Err(failure_words(e.failure).to_owned())),
    };
    let Some(unknown) = lock
        .with(|app| {
            app.by_id(id).map(|account| {
                sift_sync::ingest::unknown_to_us(&account.store.store, &remote)
                    .map_err(|e| e.to_string())
            })
        })
        .ok_or(UNREACHABLE)?
        .transpose()?
    else {
        return Ok(Err(REMOVED.to_owned()));
    };
    // Envelopes only, batched as a sync batches them. *Sift MUST NOT fetch whole messages*
    // holds here as it does for a backfill.
    let mut envelopes = Vec::with_capacity(unknown.len());
    for chunk in unknown.chunks(batch.max(1)) {
        match ErasedAdapter::fetch_envelopes(adapter, chunk) {
            Ok(mut more) => envelopes.append(&mut more),
            Err(e) => return Ok(Err(failure_words(e.failure).to_owned())),
        }
    }
    let local = lock
        .with(|app| {
            app.by_id(id)
                .map(|account| held_as(account, &remote, &envelopes))
        })
        .ok_or(UNREACHABLE)?
        .transpose()?;
    Ok(local.ok_or_else(|| REMOVED.to_owned()))
}

/// Ingest what a provider's search fetched, and answer the local identity of every identifier
/// it named that is now a row — whether it was held before or arrived just now. One whose
/// envelope did not come back vanished between the two requests, and is not a result.
fn held_as(
    account: &mut OpenAccount,
    remote: &[sift_provider::adapter::RemoteMessageId],
    envelopes: &[sift_provider::adapter::Envelope],
) -> Result<Vec<LocalId>, String> {
    if !envelopes.is_empty() {
        sift_sync::ingest::ingest_found(&mut account.store.store, envelopes, &account.ids)
            .map_err(|e| e.to_string())?;
    }
    let mut stmt = account
        .store
        .store
        .prepare("SELECT id FROM message WHERE remote_id = ?1")
        .map_err(|e| e.to_string())?;
    let mut local = Vec::with_capacity(remote.len());
    for id in remote {
        let key: Option<Vec<u8>> = stmt
            .query_row([&id.0], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(key) = key {
            let bytes: [u8; 16] = key.try_into().map_err(|_| "identity is not 16 bytes")?;
            local.push(LocalId::from_bytes(bytes));
        }
    }
    Ok(local)
}

/// One account's server hits, labelled for the merge — taken in one held step.
///
/// The terms the provider did not evaluate are applied to what it returned, and what the
/// local candidates already hold is dropped. A hit the local index also matches is a local
/// result the local cut had not reached, and is labelled as one; only what the local index
/// cannot find is the server's. Either way it is one row. An account removed while its search
/// was out labels nothing.
fn label(
    app: &mut App,
    id: AccountId,
    query: &Query,
    local_only: &Query,
    found: &[LocalId],
    local: &BTreeSet<u128>,
    folder: Option<i64>,
) -> Result<Vec<(LocalId, merge::Source, Features)>, String> {
    let Some(account) = app.by_id(id) else {
        return Ok(Vec::new());
    };
    let account: &OpenAccount = account;
    let passing: Vec<LocalId> = matching_only(account, local_only, found, folder)?
        .into_iter()
        .map(|(id, _)| id)
        .filter(|id| !local.contains(&id.as_u128()))
        .collect();
    let also_local = matching_only(account, query, &passing, folder)?;
    let also: BTreeSet<u128> = also_local.iter().map(|(id, _)| id.as_u128()).collect();
    let server_only: Vec<LocalId> = passing
        .iter()
        .copied()
        .filter(|id| !also.contains(&id.as_u128()))
        .collect();
    Ok(also_local
        .into_iter()
        .map(|(id, features)| (id, merge::Source::Local, features))
        .chain(
            server_features(account, query, &server_only)?
                .into_iter()
                .map(|(id, features)| (id, merge::Source::Server, features)),
        )
        .collect())
}

/// A provider's failure, in words a person can act on. The kind only: what the provider said
/// is a content value under D-68, and a report shown in the window is not where it belongs.
const fn failure_words(failure: Failure) -> &'static str {
    match failure {
        Failure::CredentialRefused => "it needs you to sign in again",
        Failure::Throttled { .. } => "the provider asked Sift to slow down",
        Failure::Transient | Failure::Unknown | Failure::CursorInvalidated => {
            "the provider did not answer"
        }
        Failure::Permanent => "the provider refused the search",
    }
}

/// FR-20's term as a provider is asked it, or `None` for one no provider is asked: an operator
/// this build does not know stays text, and is applied locally rather than guessed at.
pub(super) fn delegated(term: &Term) -> Option<SearchTerm> {
    Some(match term {
        Term::Word(t) => SearchTerm::Word(t.clone()),
        Term::Phrase(t) => SearchTerm::Phrase(t.clone()),
        Term::Sender(t) => SearchTerm::Sender(t.clone()),
        Term::Recipient(t) => SearchTerm::Recipient(t.clone()),
        Term::Subject(t) => SearchTerm::Subject(t.clone()),
        Term::HasAttachment(want) => SearchTerm::HasAttachment(*want),
        Term::Unread(want) => SearchTerm::Unread(*want),
        Term::Location(t) => SearchTerm::Location(t.clone()),
        Term::Before(millis) => SearchTerm::Before(*millis),
        Term::After(millis) => SearchTerm::After(*millis),
        Term::Unknown(_) => return None,
    })
}

/// D-79's features of messages a provider found, against the whole query.
///
/// **Computed from the message, not from the provider's ranking**, which is what lets a server
/// result join a merge whose other members came from local indexes (D-79). Which field matched
/// is asked of the local index, which holds every envelope field; a message whose match is in
/// none of them matched where only the server could see — its body — and is credited there.
/// The provider matched every term it was sent and the local filter every other, so coverage
/// is complete.
fn server_features(
    account: &OpenAccount,
    query: &Query,
    ids: &[LocalId],
) -> Result<Vec<(LocalId, Features)>, String> {
    let scopes: Vec<(TextScope<'_>, bool)> = query
        .terms
        .iter()
        .filter_map(|t| {
            t.text_scope()
                .map(|scope| (scope, matches!(t, Term::Phrase(_))))
        })
        .filter(|(scope, _)| !scope.is_empty())
        .collect();
    let relevance = query.carries_a_relevance_signal() && !scopes.is_empty();
    let terms = u32::try_from(scopes.len()).unwrap_or(u32::MAX);
    let store = &account.store.store;
    let mut matched = store
        .prepare(
            "SELECT EXISTS (SELECT 1 FROM message_text_key k
                            WHERE k.message_id = ?1
                              AND k.docid IN (SELECT rowid FROM message_text
                                              WHERE message_text MATCH ?2))",
        )
        .map_err(|e| e.to_string())?;
    let mut received = store
        .prepare("SELECT received_at_millis FROM message WHERE id = ?1")
        .map_err(|e| e.to_string())?;

    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let key = id.to_bytes().to_vec();
        let mut credit = |wanted: &[Column]| -> Result<bool, String> {
            if !relevance {
                return Ok(false);
            }
            for (scope, _) in &scopes {
                let columns: Vec<Column> = wanted
                    .iter()
                    .copied()
                    .filter(|c| scope.columns.contains(c))
                    .collect();
                if columns.is_empty() {
                    continue;
                }
                let hit: bool = matched
                    .query_row(rusqlite::params![key, scope.expression(&columns)], |r| {
                        r.get(0)
                    })
                    .map_err(|e| e.to_string())?;
                if hit {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        let subject = credit(&[Column::Subject])?;
        let sender = credit(&[Column::Sender])?;
        let local_body = credit(&[Column::Snippet, Column::Body])?;
        let millis: i64 = received
            .query_row([&key], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        out.push((
            *id,
            Features {
                matched_subject: subject,
                matched_sender: sender,
                matched_body: local_body || (relevance && !subject && !sender),
                matched_phrase: relevance && scopes.iter().any(|(_, phrase)| *phrase),
                terms_present: terms,
                terms_total: terms,
                received_millis: u64::try_from(millis).unwrap_or(0),
            },
        ));
    }
    Ok(out)
}
