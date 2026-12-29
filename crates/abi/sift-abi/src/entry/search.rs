use super::*;

use sift_layer::model::{
    Cursor, Operator, Position, Reading, Report, Shown, Source, TokenCheck, Values,
};
use sift_layer::{LocalAnswer, Unanswered};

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
/// **It returns at once, and reads no store to do it** (D-158, #464). The search is made off
/// the shell's loop, and the answer arrives through `callback` on it, by D-48's hop, with the
/// ticket written to `out_ticket` as its `generation`. Until then a shell says it is searching
/// — never that nothing matched.
///
/// **The latest request wins.** The next call here, to [`sift_search_more`] or to
/// [`sift_select_every_hit`], and [`sift_cancel_search`], each take this one's place: it is
/// given up between two of its steps, and its callback is never called. A call here also makes
/// a server half still out stale ([`sift_search_server`]).
///
/// The callback's status is [`SiftStatus::Ok`] with the result, or an error with an empty one
/// where a store refused or the folder is not one the account has. Everything it borrows is
/// valid for the callback only (D-66). An error from this call itself — a folder with no
/// account among them — asks for nothing and is followed by no callback.
///
/// # Safety
/// `app` and `out_ticket` must be valid; the query must point to its length in UTF-8.
/// `context` must stay valid until the answer arrives, another request takes its place or
/// [`sift_cancel_search`] returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_search(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    limit: u32,
    callback: SiftSearchCallback,
    context: *mut c_void,
    out_ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(out_ticket, || {
            layer(app)?.search(
                borrowed(query, query_len)?,
                account.anchor(),
                folder_of(folder),
                limit,
                found(callback, context),
            )
        })
    }
}

/// The shell's callback, as the layer answers a search with it.
fn found(
    callback: SiftSearchCallback,
    context: *mut c_void,
) -> impl FnOnce(u64, LocalAnswer) + Send + 'static {
    let context = context as usize;
    move |ticket, answer| {
        // Owned here and lent for the callback only — D-66. Nothing of it is held after.
        let mut held = SearchResult::default();
        let status = match answer {
            Ok(report) => {
                held.fill(report);
                SiftStatus::Ok
            }
            Err(why) => unanswered(why),
        };
        callback(context as *mut c_void, ticket, status, held.view());
    }
}

/// Why a search has no answer, as a status.
const fn unanswered(why: Unanswered) -> SiftStatus {
    match why {
        Unanswered::Failed => SiftStatus::Failed,
        Unanswered::Panicked => SiftStatus::Panicked,
    }
}

/// The next page of a search — #293.
///
/// Takes what [`sift_search`] took, and the `next` of the result whose page this follows,
/// whichever half answered it. Answers with the local results that come after it in the same
/// D-79 order, with their own `more` and `next`, so a shell that reaches the end of its list
/// asks for the next page with the cursor it was last handed — and stops where `more` is zero.
/// It is answered as [`sift_search`] is, and takes the place of a local search still being made.
///
/// **A server half still out is not cancelled**, and its answer, when it arrives, is the first
/// page again: a shell asks for the next page once the server half has answered or was never
/// asked, and appends what this answers.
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
    callback: SiftSearchCallback,
    context: *mut c_void,
    out_ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(out_ticket, || {
            layer(app)?.search_more(
                borrowed(query, query_len)?,
                account.anchor(),
                folder_of(folder),
                after.cursor(),
                limit,
                found(callback, context),
            )
        })
    }
}

/// FR-17 — select **every** hit of a search, not only the rows a shell has drawn (#294).
///
/// Takes what [`sift_search`] took, and every row the shell's list holds for this query, in two
/// lists by what `sources` labelled it: `shown_local` ([`SIFT_SOURCE_LOCAL`]) and `shown_server`
/// ([`SIFT_SOURCE_SERVER`]). The selection becomes every local match of the query in D-79's
/// order, however many pages that is, then each shown row the walk did not reach that is still a
/// result — in scope, not hidden by a queued gesture, and answering the query's state terms now.
/// **A local row is asked the query's other operators again, and a server row is not** (#484):
/// one drawn under `in:inbox` and moved since is left out, and one only a server found may match
/// in ways this store does not know. It is marked as made over search results, as
/// [`sift_select_hits`] marks it, so permanent delete is absent over it. A gesture then acts on
/// all of it as one undo group, and the flush batches it to each account's declared size.
///
/// **It returns at once, with nothing selected** (D-158, #464). The hits are gathered off the
/// shell's loop and selected on it, just before `callback` is told what now is: a gesture made
/// in between finds nothing selected and is refused, and one already being carried out keeps
/// the messages it began with. What is selected is every hit that had arrived when this was
/// called. Asked again for the same query while its answer is still the selection — as a shell
/// does when the servers have added to its list — it adds what `shown` gained and nothing that
/// arrived meanwhile. `shown` is the two lists together.
///
/// It takes the place of a local search still being made, and is never answered once a newer
/// request, [`sift_select`], [`sift_select_hits`] or [`sift_cancel_search`] has taken its own.
/// It is answered with an error, and nothing is selected, where a store refused or an account
/// was removed meanwhile. An error from this call itself — an account the installation does not
/// hold among them — leaves the selection as it was, and is followed by no callback.
///
/// # Safety
/// `app` and `out_ticket` must be valid; the query must point to its length in UTF-8, and
/// each of `shown_local` and `shown_server` to its count of identifiers. `context` as for
/// [`sift_search`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_select_every_hit(
    app: *mut SiftApp,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    shown_local: *const SiftId,
    shown_local_count: usize,
    shown_server: *const SiftId,
    shown_server_count: usize,
    callback: SiftSelectionCallback,
    context: *mut c_void,
    out_ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(out_ticket, || {
            let context = context as usize;
            layer(app)?.select_every_hit(
                borrowed(query, query_len)?,
                account.anchor(),
                folder_of(folder),
                Shown {
                    local: messages(shown_local, shown_local_count)?,
                    server: messages(shown_server, shown_server_count)?,
                },
                move |ticket, answer| {
                    let (status, selected) = match answer {
                        Ok(ids) => (SiftStatus::Ok, ids),
                        Err(why) => (unanswered(why), Vec::new()),
                    };
                    let selected: Vec<SiftId> = selected
                        .iter()
                        .map(|id| SiftId::from_u128(id.as_u128()))
                        .collect();
                    callback(
                        context as *mut c_void,
                        ticket,
                        status,
                        SiftRows::new(&selected),
                    );
                },
            )
        })
    }
}

/// What [`sift_select_every_hit`] selected, delivered on the shell's main loop.
///
/// `ticket` is the one the call wrote. `selected` is every message now selected, valid for the
/// callback only: how many the next action applies to, and which of the rows a shell shows are
/// among them. D-48's rule holds inside: receive, record, return.
pub type SiftSelectionCallback = extern "C" fn(
    context: *mut c_void,
    ticket: u64,
    status: SiftStatus,
    selected: SiftRows<'_, SiftId>,
);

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
/// of it for the provider's search request and every envelope fetch (D-122), so a selection or
/// a gesture waits for a store step at most — never for a slow server — and the next
/// keystroke's [`sift_search`] waits for nothing. Each held step finds its account again by
/// identity, so an account removed while its request was out contributes nothing and its half
/// is reported skipped; and a query changed meanwhile makes this answer stale, which is never
/// delivered.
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
            let context = context as usize;
            layer(app)?.search_server(
                borrowed(query, query_len)?,
                account.anchor(),
                folder_of(folder),
                limit,
                move |generation, answer| {
                    // Owned here and lent for the callback only — D-66. Nothing of it is held
                    // after.
                    let mut held = SearchResult::default();
                    let status = match answer {
                        Ok(report) => {
                            held.fill(report);
                            SiftStatus::Ok
                        }
                        Err(Failed) => SiftStatus::Failed,
                    };
                    callback(context as *mut c_void, generation, status, held.view());
                },
            )
        })
    }
}

/// Stop waiting for either half of a search, and for a selection of every hit — FR-21, D-158.
///
/// After this returns, no answer to any request made before it is delivered, so a shell may
/// free the context it handed [`sift_search`], [`sift_search_more`], [`sift_search_server`] or
/// [`sift_select_every_hit`]. Called when a search is cleared and when the view that asked goes
/// away. A selection that was still being gathered is left empty. Synchronous for the reason
/// [`sift_cancel_observation`] is: a delivery computed before the cancel finds nothing to call.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_cancel_search(app: *mut SiftApp) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app) }?.cancel_search())
}

/// A search's answer, delivered on the shell's main loop: the local half's, a next page's, or
/// the server half's.
///
/// `generation` is the number the call that asked handed back; a shell that asked again since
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

impl SearchResult {
    /// Take one report, replacing whatever was held — both halves of a search are held in this
    /// one shape, so a shell draws either with one code path.
    fn fill(&mut self, report: Report) {
        self.interpretation = report.interpretation.join("; ");
        self.caveats = report.caveats.join("\n");
        self.delegable = u32::try_from(report.delegable_accounts).unwrap_or(u32::MAX);
        self.next = report.next;
        self.failed = u32::try_from(report.failed_accounts).unwrap_or(u32::MAX);
        self.sources = report
            .hits
            .iter()
            .map(|h| match h.source {
                Source::Local => SIFT_SOURCE_LOCAL,
                Source::Server => SIFT_SOURCE_SERVER,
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
    pub(crate) fn of(next: Option<Cursor>) -> Self {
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
    fn cursor(self) -> Cursor {
        Cursor {
            after: (self.placed != 0).then(|| Position {
                weight: self.weight,
                received_millis: self.received_millis,
                message: self.message.message(),
            }),
        }
    }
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
    unsafe {
        guard_out(out, || {
            let operators = sift_layer::query_operators()
                .iter()
                .map(|o| {
                    let words = match o.field.values() {
                        Values::OneOf(words) => words.join("\n"),
                        _ => String::new(),
                    };
                    (o, words)
                })
                .collect();
            handle(app)?
                .query_operators
                .lend(operators, SiftQueryOperator::of)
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
    unsafe {
        guard_out(out, || {
            let tokens = sift_layer::check_query(borrowed(query, query_len)?);
            handle(app)?.query_check.lend(tokens, SiftQueryToken::of)
        })
    }
}

impl SiftQueryOperator<'static> {
    fn of((o, words): &'static (&'static Operator, String)) -> Self {
        Self {
            name: SiftStr::new(o.name),
            values: match o.field.values() {
                Values::Text => SIFT_QUERY_VALUES_TEXT,
                Values::OneOf(_) => SIFT_QUERY_VALUES_ONE_OF,
                Values::Date => SIFT_QUERY_VALUES_DATE,
                Values::Folder => SIFT_QUERY_VALUES_FOLDER,
            },
            choices: SiftStr::new(words),
            canonical: u8::from(o.canonical),
        }
    }
}

impl SiftQueryToken<'static> {
    fn of(t: &'static TokenCheck) -> Self {
        Self {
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
        }
    }
}
