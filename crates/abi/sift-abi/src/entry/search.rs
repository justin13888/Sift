use super::*;

/// FR-19, FR-20 and FR-21 — search, with the interpretation the user is shown.
///
/// `account` narrows it to one account, and zero is every account — the same anchor
/// [`sift_observe_messages`] takes, so a window that is looking at one mailbox can search the
/// one it is looking at. FR-20's *narrow to this account* is a scope rather than a query term:
/// spelling it as an operator would mean parsing, translating and explaining a word for
/// something the shell already knows.
///
/// `folder` narrows it further, to one of that account's folders as [`sift_folders`] listed
/// it, and zero is all of them (#196). A folder with no account, or one the account does not
/// have, is an error rather than an empty result.
///
/// **The interpretation crosses the boundary as a result, not as a debug aid.** A query that
/// found nothing and one that was misread look identical from the results alone, and
/// `form:alice` is a plausible typo for `from:alice`. So is the caveat list: empty results and
/// unsearched fields also look identical, and a person who searches `has:attachment`, gets
/// nothing, and concludes they have no attachments has been misled by a filter that was never
/// evaluated.
///
/// **It takes the session, and waits for no provider to take it** (#262): a server half
/// running on the worker ([`sift_search_server`]) holds the session only across its store
/// steps and lets go of it for every round trip (D-122), so this call waits for a store read
/// at most.
///
/// # Safety
/// `app` and `out` must be valid; the strings must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_search(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    limit: u32,
    out: *mut SiftSearch<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let query = borrowed(query, query_len)?;
            let layer = layer(app).ok_or(())?;
            let report = local_search(layer, query, account, folder, None, limit)?;

            // A fresher local half supersedes any server half still in flight: its answer was
            // to an older query, and delivering it would replace these rows with that one's.
            layer
                .search_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

            hold(layer, report)
        })
    }
}

/// The next page of a search — #293.
///
/// Takes what [`sift_search`] took, and the `next` of the result whose page this follows,
/// whichever half answered it. Returns the local results that come after it in the same D-79
/// order, with their own `more` and `next`, so a shell that reaches the end of its list asks
/// for the next page with the cursor it was last handed — and stops where `more` is zero.
///
/// **It supersedes nothing.** A server half still out is not cancelled, and its answer, when it
/// arrives, is the first page again: a shell asks for the next page once the server half has
/// answered or was never asked, and appends what this returns. The rows replace the previous
/// search's in the layer's keeping, as every search's do, so a shell copies them out first.
///
/// # Safety
/// As [`sift_search`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_search_more(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    after: SiftSearchCursor,
    limit: u32,
    out: *mut SiftSearch<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let query = borrowed(query, query_len)?;
            let layer = layer(app).ok_or(())?;
            let report = local_search(layer, query, account, folder, Some(after.cursor()), limit)?;
            hold(layer, report)
        })
    }
}

/// FR-17 — select **every** hit of a search, not only the rows a shell has drawn (#294).
///
/// Takes what [`sift_search`] took, and `shown`: every row the shell's list holds for this
/// query, server results among them. The selection becomes every local match of the query in
/// D-79's order, however many pages that is, then each shown row the walk did not reach that
/// is still a result — in scope, not hidden by a queued gesture, and answering the query's
/// state terms now. It is marked as made over search results, as [`sift_select_hits`] marks
/// it, so permanent delete is absent over it. A gesture then acts on all of it as one undo
/// group, and the flush batches it to each account's declared size.
///
/// `out_count` is how many messages were selected — what a shell says the next action
/// applies to. An account the installation does not hold is an error, and so is a store that
/// refused; the selection is then left as it was.
///
/// # Safety
/// `app` and `out_count` must be valid; the query must point to its length in UTF-8, and
/// `shown` to `shown_count` identifiers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_select_every_hit(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    shown: *const SiftId,
    shown_count: usize,
    out_count: *mut u32,
) -> SiftStatus {
    unsafe {
        guard_out(out_count, || {
            let query = borrowed(query, query_len)?;
            if shown.is_null() && shown_count > 0 {
                return Err(());
            }
            let shown: Vec<sift_foundation::identity::LocalId> = if shown_count == 0 {
                Vec::new()
            } else {
                core::slice::from_raw_parts(shown, shown_count)
                    .iter()
                    .map(|id| sift_foundation::identity::LocalId::from_u128(id.to_u128()))
                    .collect()
            };
            let folder = folder_scope(account, folder)?;
            let layer = layer(app).ok_or(())?;
            let mut session = layer.session.lock().map_err(|_| ())?;
            let named = if account == SiftId::from_u128(0) {
                None
            } else {
                // Unlike a search's, an account that is not held is refused: selecting every
                // account's hits for a scope that named one would act on mail nobody asked for.
                Some(
                    session
                        .app()
                        .accounts()
                        .find(|(_, a)| a.id.as_u128() == account.to_u128())
                        .map(|(name, _)| name.clone())
                        .ok_or(())?,
                )
            };
            let count = session
                .app_mut()
                .select_every_hit(query, named.as_deref(), folder, &shown)
                .map_err(|_| ())?;
            Ok(u32::try_from(count).unwrap_or(u32::MAX))
        })
    }
}

/// The local half, from the top or after a cursor, with the session held for its store reads.
fn local_search(
    layer: &crate::layer::Layer,
    query: &str,
    account: SiftId,
    folder: i64,
    after: Option<sift_app::search::Cursor>,
    limit: u32,
) -> Result<sift_app::search::Report, ()> {
    let folder = folder_scope(account, folder)?;
    let mut session = layer.session.lock().map_err(|_| ())?;
    // The same anchor a message-list observation takes, and zero means the same thing: D-4's
    // unified stream rather than an account nobody has. FR-20's narrowing is a scope rather
    // than a query term — an operator would have to be parsed, spelled and translated, and the
    // account is a fact the shell already holds.
    let named = if account == SiftId::from_u128(0) {
        None
    } else {
        session
            .app()
            .accounts()
            .find(|(_, a)| a.id.as_u128() == account.to_u128())
            .map(|(name, _)| name.clone())
    };
    let app = session.app_mut();
    match after {
        None => app.search_in(query, named.as_deref(), folder, limit),
        Some(after) => app.search_after(query, named.as_deref(), folder, after, limit),
    }
    .map_err(|_| ())
}

/// Keep `report` in the layer and hand out a view of it.
///
/// # Safety
/// The view borrows from the layer's held search, which the layer replaces only on the next
/// search — the call that also tells the shell to stop reading the previous one.
unsafe fn hold(
    layer: &crate::layer::Layer,
    report: sift_app::search::Report,
) -> Result<SiftSearch<'static>, ()> {
    let mut held = layer.search.lock().map_err(|_| ())?;
    held.fill(report);
    // SAFETY: the caller's obligation.
    Ok(unsafe { extend_search(held.view()) })
}

/// FR-21 — the server half of a search, run on the layer's worker (#49, D-19).
///
/// Takes what [`sift_search`] took, the folder scope included, and **returns at once**: the
/// provider is asked on the worker, never on the shell's loop, so this call itself never waits
/// for a server. A shell calls this after drawing the local half, when that half's
/// `delegable_accounts` is non-zero. The answer — the local and server results merged under
/// D-79, each row labelled by `sources` — arrives through `callback` on the shell's main loop
/// by D-48's hop, with the `generation` written to `out_generation` here.
///
/// **A newer search supersedes this one's delivery.** The next [`sift_search`], the next call
/// here, and [`sift_cancel_search`] each make this answer stale, and a stale answer is never
/// delivered — so a provider that answers an older query after a person typed another never
/// replaces the fresher local rows. The work itself is not interrupted once begun; a request
/// superseded before the worker reached it is never sent at all.
///
/// **Nothing on the shell's loop waits for it** (#182, #262). The worker holds the session
/// only for the plan, the store reads, the ingest of what was found and the merge, and lets go
/// of it for the provider's search request and every envelope fetch (D-122), so the next
/// keystroke's [`sift_search`], a selection or a gesture waits for a store step at most — never
/// for a slow server. Each held step finds its account again by identity, so an account removed
/// while its request was out contributes nothing and its half is reported skipped; and a query
/// changed meanwhile makes this answer stale, which is never delivered.
///
/// The callback's status is [`SiftStatus::Ok`] with the merged result, or an error with an
/// empty one where the store refused — the local rows the shell already shows stand. A
/// provider that fails or is held back by the tier is not an error: the result says so in its
/// caveats. Everything it borrows is valid for the callback only (D-66).
///
/// # Safety
/// `app` and `out_generation` must be valid; the query must point to its length in UTF-8.
/// `context` must stay valid until the delivery arrives or [`sift_cancel_search`] returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_search_server(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    limit: u32,
    callback: SiftSearchCallback,
    context: *mut c_void,
    out_generation: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(out_generation, || {
            let query = borrowed(query, query_len)?;
            folder_scope(account, folder)?;
            let layer = layer(app).ok_or(())?;
            let generation = layer
                .search_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            {
                let mut pending = layer.server_search.lock().map_err(|_| ())?;
                pending.request = Some(crate::layer::SearchRequest {
                    generation,
                    query: query.to_owned(),
                    account: account.to_u128(),
                    folder,
                    limit,
                });
                pending.sink = Some(crate::layer::SearchSink {
                    generation,
                    callback,
                    context: context as usize,
                });
            }
            if layer.dispatch(crate::layer::Job::Search) {
                Ok(generation)
            } else {
                Err(())
            }
        })
    }
}

/// Stop waiting for the server half — FR-21.
///
/// After this returns, no answer to any request made before it is delivered, so a shell may
/// free the context it handed [`sift_search_server`]. Called when a search is cleared and when
/// the view that asked goes away. Synchronous for the reason [`sift_cancel_observation`] is:
/// a delivery computed before the cancel finds nothing to call.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_cancel_search(app: *mut SiftApp) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        layer
            .search_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut pending = layer.server_search.lock().map_err(|_| ())?;
        pending.request = None;
        pending.sink = None;
        pending.done = None;
        Ok(())
    })
}

/// The server half's answer, delivered on the shell's main loop.
///
/// `generation` is the one [`sift_search_server`] handed back; a shell that asked again since
/// will not receive this one, but it may compare anyway. `status` is [`SiftStatus::Ok`] with
/// the merged result, or an error with an empty one. D-48's rule holds inside: receive,
/// record, return.
pub type SiftSearchCallback = extern "C" fn(
    context: *mut c_void,
    generation: u64,
    status: SiftStatus,
    result: SiftSearch<'_>,
);

/// Sift's own store.
pub const SIFT_SOURCE_LOCAL: u32 = 0;
/// The provider's search found it and Sift's own index did not — usually a word in a body
/// nobody has opened. Only [`sift_search_server`]'s answer carries it; the label exists
/// because a merge that does not distinguish the two is the mistake FR-21 is about.
pub const SIFT_SOURCE_SERVER: u32 = 1;

impl crate::layer::SearchResult {
    /// Take one report, replacing whatever was held — both halves of a search are held in this
    /// one shape, so a shell draws either with one code path.
    fn fill(&mut self, report: sift_app::search::Report) {
        self.interpretation = report.interpretation.join("; ");
        self.caveats = report.caveats.join("\n");
        self.delegable = u32::try_from(report.delegable_accounts).unwrap_or(u32::MAX);
        self.next = report.next;
        self.failed = u32::try_from(report.failed_accounts).unwrap_or(u32::MAX);
        self.sources = report
            .hits
            .iter()
            .map(|h| match h.source {
                sift_app::search::Source::Local => SIFT_SOURCE_LOCAL,
                sift_app::search::Source::Server => SIFT_SOURCE_SERVER,
            })
            .collect();
        // The records point into the rows, so the old records go before the rows they borrow.
        self.rows.clear();
        self.owned = report.hits.into_iter().map(|h| h.row).collect();
        // SAFETY: the records borrow from `self.owned`, which is replaced only by the next
        // `fill` — and that clears these first.
        self.rows = self
            .owned
            .iter()
            .map(|r| unsafe { extend_row(row_of(r)) })
            .collect();
    }

    /// What is held, as the boundary carries it.
    fn view(&self) -> SiftSearch<'_> {
        SiftSearch {
            rows: SiftRows::new(&self.rows),
            interpretation: SiftStr::new(&self.interpretation),
            caveats: SiftStr::new(&self.caveats),
            delegable_accounts: self.delegable,
            sources: SiftRows::new(&self.sources),
            failed_accounts: self.failed,
            more: u8::from(self.next.is_some()),
            next: SiftSearchCursor::of(self.next),
        }
    }
}

/// Where the next page of a search starts — #293. A shell hands it back to
/// [`sift_search_more`] as it was handed out, and reads nothing in it.
///
/// A place in D-79's merged order rather than a count of rows already shown, so mail that
/// arrives or is archived between pages shifts neither a repeat nor a gap into the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SiftSearchCursor {
    /// Non-zero where the next page starts after the result below; zero where it starts from
    /// the top, because the page held no local result to start after.
    pub placed: u8,
    /// The field credit that result was ordered on.
    pub weight: u8,
    /// That result's received time, in milliseconds since the epoch.
    pub received_millis: u64,
    /// That result's identity.
    pub message: SiftId,
}

impl SiftSearchCursor {
    /// The cursor a report carries; all zero where it carries none.
    pub(crate) fn of(next: Option<sift_app::search::Cursor>) -> Self {
        match next.and_then(|n| n.after) {
            Some(place) => Self {
                placed: 1,
                weight: place.weight,
                received_millis: place.received_millis,
                message: SiftId::from_u128(place.message.as_u128()),
            },
            None => Self {
                placed: 0,
                weight: 0,
                received_millis: 0,
                message: SiftId::from_u128(0),
            },
        }
    }

    /// What the application continues from.
    fn cursor(self) -> sift_app::search::Cursor {
        sift_app::search::Cursor {
            after: (self.placed != 0).then(|| sift_app::search::Position {
                weight: self.weight,
                received_millis: self.received_millis,
                message: sift_foundation::identity::LocalId::from_u128(self.message.to_u128()),
            }),
        }
    }
}

/// A held search, handed out with the layer's lifetime.
///
/// # Safety
/// The view must borrow from storage the layer replaces only on a call that tells the shell
/// to stop reading it.
const unsafe fn extend_search(s: SiftSearch<'_>) -> SiftSearch<'static> {
    // SAFETY: the caller's obligation. The lifetime is the only thing that changes.
    unsafe { core::mem::transmute::<SiftSearch<'_>, SiftSearch<'static>>(s) }
}

/// What a search found, and what it understood.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSearch<'a> {
    /// The same fixed-layout row the list uses, so a shell draws results with the code it
    /// already has.
    pub rows: SiftRows<'a, SiftMessageRow<'a>>,
    /// How each term was read, joined by `; `. Shown to the user, not logged.
    pub interpretation: SiftStr<'a>,
    /// What this build could not answer about this query, one per line. Empty is the good
    /// case and means exactly that.
    pub caveats: SiftStr<'a>,
    /// How many accounts could have been asked to search server-side, and were not. Non-zero
    /// is the shell's cue to call [`sift_search_server`]; always zero in that call's answer.
    pub delegable_accounts: u32,
    /// Where each row came from — [`SIFT_SOURCE_LOCAL`] or [`SIFT_SOURCE_SERVER`] — in step
    /// with `rows`. Beside them rather than in them, so a result row stays byte-identical to a
    /// list row and a shell draws both with one code path.
    pub sources: SiftRows<'a, u32>,
    /// How many accounts' servers were asked and did not answer. Always zero from
    /// [`sift_search`]. Non-zero is the shell's cue to offer asking again: the caveats say
    /// which, and why, and this says that asking again is worth offering.
    pub failed_accounts: u32,
    /// Non-zero where more local matches exist past these rows (#293). A shell shows the count
    /// as incomplete — "200 messages" read as all of them is the mistake — and asks
    /// [`sift_search_more`] for the next page when the list reaches its end.
    pub more: u8,
    /// Where the next page starts, for [`sift_search_more`]. Meaningful only where `more` is
    /// non-zero.
    pub next: SiftSearchCursor,
}

/// An operator whose value is any text — a name, an address, a word.
pub const SIFT_QUERY_VALUES_TEXT: u32 = 0;
/// An operator whose value is one of the words in its `choices`, and nothing else.
pub const SIFT_QUERY_VALUES_ONE_OF: u32 = 1;
/// An operator whose value is a date, written `YYYY-MM-DD`.
pub const SIFT_QUERY_VALUES_DATE: u32 = 2;
/// An operator whose value is a folder: its role (`inbox`) or its name, quoted where it has
/// spaces — the names [`sift_folders`] lists.
pub const SIFT_QUERY_VALUES_FOLDER: u32 = 3;

/// One operator name FR-20's grammar accepts.
///
/// These are words of the query language, not of prose: the same in every locale, and what
/// the parser itself matches against, so a shell that completes from them cannot offer one the
/// search would read as text. Describing an operator to a person is the shell's job (D-56).
#[derive(Debug)]
#[repr(C)]
pub struct SiftQueryOperator<'a> {
    /// The name, without its colon.
    pub name: SiftStr<'a>,
    /// What its value is drawn from — one of the `SIFT_QUERY_VALUES_*` constants.
    pub values: u32,
    /// For [`SIFT_QUERY_VALUES_ONE_OF`], every accepted value, one per line; empty otherwise.
    pub choices: SiftStr<'a>,
    /// Non-zero for the name to offer. An alias (`sender` for `from`) is accepted where typed
    /// and not worth offering beside the name it duplicates.
    pub canonical: u8,
}

/// A word, searched for everywhere.
pub const SIFT_TOKEN_TEXT: u32 = 0;
/// A quoted phrase.
pub const SIFT_TOKEN_PHRASE: u32 = 1;
/// An operator and a value it accepts.
pub const SIFT_TOKEN_OPERATOR: u32 = 2;
/// An operator with nothing after its colon — a query still being typed, searched as the word.
pub const SIFT_TOKEN_NEEDS_VALUE: u32 = 3;
/// `name:value` where `name` is no operator: searched as text.
pub const SIFT_TOKEN_UNKNOWN_OPERATOR: u32 = 4;
/// An operator with a value it does not accept (`is:flagged`, `before:yesterday`): searched
/// as text.
pub const SIFT_TOKEN_UNACCEPTED_VALUE: u32 = 5;
/// An opening quote with no closing one: the words after it are searched as words.
pub const SIFT_TOKEN_UNCLOSED_QUOTE: u32 = 6;

/// One token of a query, and how the search will read it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftQueryToken<'a> {
    /// Byte offset of the token in the UTF-8 query the shell passed.
    pub start: usize,
    /// Its length in bytes.
    pub len: usize,
    /// One of the `SIFT_TOKEN_*` constants.
    pub reading: u32,
    /// For an unknown operator, the operator name it is probably a typo of; for an unaccepted
    /// value, the accepted value it is probably a typo of; empty where nothing is close. A word
    /// of the grammar, so a shell may show it as it is.
    pub suggestion: SiftStr<'a>,
}

/// FR-20's vocabulary — every operator name the search accepts, canonical names first.
///
/// Does not take the session, so it never waits on a sync or a server search. The rows are
/// borrowed like every other row array here, and live in the layer until the next call.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_query_operators(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftQueryOperator<'static>>,
) -> SiftStatus {
    use sift_app::search::{OPERATORS, Values};
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let mut held = layer.query_operators.lock().map_err(|_| ())?;
            let (rows, choices) = &mut *held;
            rows.clear();
            *choices = OPERATORS
                .iter()
                .map(|o| match o.field.values() {
                    Values::OneOf(words) => words.join("\n"),
                    _ => String::new(),
                })
                .collect();
            *rows = OPERATORS
                .iter()
                .zip(choices.iter())
                .map(|(o, words)| SiftQueryOperator {
                    name: SiftStr::new(o.name),
                    values: match o.field.values() {
                        Values::Text => SIFT_QUERY_VALUES_TEXT,
                        Values::OneOf(_) => SIFT_QUERY_VALUES_ONE_OF,
                        Values::Date => SIFT_QUERY_VALUES_DATE,
                        Values::Folder => SIFT_QUERY_VALUES_FOLDER,
                    },
                    // SAFETY: the text lives in `choices`, beside these records, and both are
                    // replaced only by the next call.
                    choices: SiftStr::new(extend(words)),
                    canonical: u8::from(o.canonical),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(rows)))
        })
    }
}

/// FR-20 — how each token of a query will be read, before it is run.
///
/// [`sift_search`] never rejects a query: a term it does not understand is searched as text,
/// which is right for the results and wrong for the person typing, because `form:alice` read
/// as a word looks exactly like a search that found nothing. This is the other half, cheap
/// enough for every keystroke — it parses and nothing else, and does not take the session, so
/// it never waits on a sync or a server search.
///
/// The rows are borrowed like every other row array here and live in the layer until the next
/// call. The offsets are into the bytes passed.
///
/// # Safety
/// `app` and `out` must be valid; the query must point to its length in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_check_query(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    out: *mut SiftRows<'static, SiftQueryToken<'static>>,
) -> SiftStatus {
    use sift_app::search::Reading;
    unsafe {
        guard_out(out, || {
            let query = borrowed(query, query_len)?;
            let layer = layer(app).ok_or(())?;
            let mut held = layer.query_check.lock().map_err(|_| ())?;
            *held = sift_app::search::check(query)
                .into_iter()
                .map(|t| SiftQueryToken {
                    start: t.start,
                    len: t.len,
                    reading: match t.reading {
                        Reading::Text => SIFT_TOKEN_TEXT,
                        Reading::Phrase => SIFT_TOKEN_PHRASE,
                        Reading::Operator => SIFT_TOKEN_OPERATOR,
                        Reading::NeedsValue => SIFT_TOKEN_NEEDS_VALUE,
                        Reading::UnknownOperator => SIFT_TOKEN_UNKNOWN_OPERATOR,
                        Reading::UnacceptedValue => SIFT_TOKEN_UNACCEPTED_VALUE,
                        Reading::UnclosedQuote => SIFT_TOKEN_UNCLOSED_QUOTE,
                    },
                    suggestion: t.suggestion.map_or_else(SiftStr::null, SiftStr::new),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&held)))
        })
    }
}

/// FR-21's server half, on the worker: ask, then hop the answer to the shell's loop.
///
/// **Held a step at a time** — D-122. [`sift_app::App::search_with_server_held`] lends each
/// account's adapter for its conversation and takes the session only for the plan, the store
/// reads, the ingest and the merge, so a gesture on the shell's loop made during a server
/// search waits for a store step rather than for the provider. An account whose adapter is
/// already out — a flush the shell's loop started — is refused as busy, as D-122 refuses a
/// second job, and the report says its half was skipped.
///
/// A request superseded before this reached it is not sent: nothing leaves the process for a
/// query nobody is looking at any more.
pub(super) fn search_now(layer: &Layer) {
    use std::sync::atomic::Ordering;
    let Some(request) = layer
        .server_search
        .lock()
        .ok()
        .and_then(|mut pending| pending.request.take())
    else {
        return;
    };
    if layer.search_generation.load(Ordering::SeqCst) != request.generation {
        return;
    }
    let mut held = crate::layer::Held::new(layer);
    let named = if request.account == 0 {
        Some(None)
    } else {
        sift_app::Locked::with(&mut held, |app| {
            app.accounts()
                .find(|(_, a)| a.id.as_u128() == request.account)
                .map(|(name, _)| Some(name.clone()))
        })
        .flatten()
    };
    // `Held` notifies a waiter after every step, which is where an adapter comes back.
    let report = named.and_then(|named| {
        sift_app::App::search_with_server_held(
            &mut held,
            &request.query,
            named.as_deref(),
            (request.folder != 0).then_some(request.folder),
            request.limit,
        )
        .ok()
    });
    if let Ok(mut pending) = layer.server_search.lock() {
        pending.done = Some((request.generation, report));
    }
    serve_waiting(layer);
    layer.while_live(|| {
        crate::layer::post(
            layer,
            Task::Searched {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    });
}

/// Hand the server half's answer to the shell that asked, if it is still the current search.
///
/// Taken whole and every lock released before the callback, for the reason [`deliver`] gives:
/// a shell may call back into the layer on the next turn of its loop, and a search callback
/// that redraws the list can reach [`sift_search`] synchronously.
pub(super) fn deliver_search(layer: &Layer) {
    use std::sync::atomic::Ordering;
    let (generation, report, sink) = {
        let Ok(mut pending) = layer.server_search.lock() else {
            return;
        };
        let Some((generation, report)) = pending.done.take() else {
            return;
        };
        let Some(sink) = pending.sink.filter(|s| s.generation == generation) else {
            return;
        };
        (generation, report, sink)
    };
    // Superseded between the worker's answer and this turn of the loop.
    if layer.search_generation.load(Ordering::SeqCst) != generation {
        return;
    }
    // Owned here and lent for the callback only — D-66. The layer holds nothing of it after.
    let mut held = crate::layer::SearchResult::default();
    let status = match report {
        Some(report) => {
            held.fill(report);
            SiftStatus::Ok
        }
        None => SiftStatus::Failed,
    };
    (sink.callback)(sink.context as *mut c_void, generation, status, held.view());
}
