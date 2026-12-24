//! The report's words: what the search covered, what it could not, and how each term was read.

use super::*;

/// What the server half managed to cover, across every account in scope.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Coverage {
    /// Every account's server searched the text, so unopened bodies were reached.
    pub(super) bodies: bool,
    /// Attachment presence is known for every message in scope: each account records it at
    /// ingest, or its server evaluated it itself.
    pub(super) attachments: bool,
}

/// Whether one account's attachment presence is known once its server half is done (#288).
///
/// `at_ingest` is whether the account holds presence for every message itself. `server` is
/// `None` where its server was not asked or did not answer, and otherwise whether the request
/// it answered evaluated `has:attachment` — which a query that does not use the operator has
/// nothing to evaluate, so it is `true` there. A server that was skipped or failed withdraws
/// nothing the account's own ingest already holds, and one that answered covers an account that
/// does not.
pub(super) const fn presence_known(at_ingest: bool, server: Option<bool>) -> bool {
    at_ingest || matches!(server, Some(true))
}

/// What this build cannot answer about a particular query.
///
/// Keyed on the terms actually used rather than listed unconditionally: a caveat printed under
/// every search is one nobody reads, and the one that matters is the one about the operator the
/// user just typed.
///
/// `coverage` is what the server half reached for every account in scope; each caveat it
/// makes untrue is dropped, and none is dropped on the strength of a server that was not asked.
pub(super) fn caveats(query: &Query, coverage: Coverage) -> Vec<String> {
    let mut out = Vec::new();
    if !coverage.bodies
        && query.terms.iter().any(|t| {
            t.text_scope()
                .is_some_and(|s| s.columns.contains(&Column::Body))
        })
    {
        out.push(
            "Message bodies are searched only for messages you have opened. Sift indexes a \
             body when it is first fetched, so mail nobody has opened was matched on its \
             sender, recipients, subject and preview."
                .to_owned(),
        );
    }
    if !coverage.attachments
        && query
            .terms
            .iter()
            .any(|t| matches!(t, Term::HasAttachment(_)))
    {
        out.push(
            "`has:attachment` was judged only for messages you have opened on an account whose \
             sync does not record attachments, or has not yet recorded them for the mail it \
             held before it began. Where an envelope does not say whether a message carries \
             one, the structure is fetched only when a message is opened, which is what keeps \
             a forty-megabyte part free until asked for — so unopened mail there was treated \
             as carrying none."
                .to_owned(),
        );
    }
    out
}

/// What a search says while `accounts` of those in scope rebuild their index (D-80) — under
/// any query that asks the index for text, which is the part the rebuild affects.
pub(super) fn rebuilding(query: &Query, accounts: usize) -> Option<String> {
    (accounts > 0 && query.terms.iter().any(|t| t.text_scope().is_some())).then(|| {
        let which = if accounts == 1 {
            "One account's search index is"
        } else {
            "Some accounts' search indexes are"
        };
        format!(
            "{which} being rebuilt for this version of Sift, so text there may not be found \
             until that finishes. Nothing needs to be downloaded again."
        )
    })
}

/// How a term was read, in words a person can check against what they typed.
pub(super) fn describe(term: &Term) -> String {
    match term {
        Term::Word(t) => format!("anywhere: {t}"),
        Term::Phrase(t) => format!("the exact phrase: {t}"),
        Term::Sender(t) => format!("from: {t}"),
        Term::Recipient(t) => format!("to: {t}"),
        Term::Subject(t) => format!("subject: {t}"),
        Term::HasAttachment(true) => "with an attachment".to_owned(),
        Term::HasAttachment(false) => "without an attachment".to_owned(),
        Term::Unread(true) => "unread".to_owned(),
        Term::Unread(false) => "already read".to_owned(),
        Term::Location(t) => format!("in: {t}"),
        Term::Before(t) => format!("before: {t}"),
        Term::After(t) => format!("after: {t}"),
        // The one worth showing plainly: it looks like an operator and was read as text.
        Term::Unknown(t) => format!("anywhere: {t} — read as text, not as an operator"),
    }
}
