//! Targets. Every request Sift makes of this provider is one of these.

use super::*;

#[must_use]
pub fn profile_target() -> String {
    format!("{USER}/profile")
}

#[must_use]
pub fn labels_target() -> String {
    format!("{USER}/labels")
}

/// One page of a folder's backfill.
///
/// `includeSpamTrash` is left at its default of false for every folder **except** the two it
/// would otherwise hide, because a mailbox whose trash cannot be listed is one where FR-13's
/// delete has nowhere visible to put anything.
#[must_use]
pub fn list_target(folder: &RemoteFolderId, page: Option<&str>, page_size: u32) -> String {
    let mut target = format!(
        "{USER}/messages?maxResults={page_size}&labelIds={}",
        encode(&folder.0)
    );
    if matches!(folder.0.as_str(), crate::label::TRASH | crate::label::SPAM) {
        target.push_str("&includeSpamTrash=true");
    }
    if let Some(page) = page {
        target.push_str(&format!("&pageToken={}", encode(page)));
    }
    target
}

/// A server-side search — FR-21. The same list endpoint a backfill walks, asked with the
/// provider's own query parameter instead of a label, and one page of at most `limit`.
///
/// Spam and trash stay excluded, which is the provider's default and the same scope its own
/// search box has.
#[must_use]
pub fn search_target(query: &str, limit: u32) -> String {
    format!("{USER}/messages?maxResults={limit}&q={}", encode(query))
}

/// FR-20's terms, written in the provider's query syntax.
///
/// Every value is **quoted**, so nothing a person types can become an operator the grammar did
/// not parse: `from:"a OR b"` is text, not a disjunction. The syntax has no escape inside a
/// quoted value, so a quote a person typed is replaced by a space, which is what the provider's
/// own tokenizer would have split on anyway. Dates go as epoch seconds, which the syntax accepts
/// and which carry no time zone for it to reinterpret.
///
/// # Errors
/// The term this provider's declared capability does not cover — a location. The caller was
/// told not to send it, and refusing is how a term is kept from being silently dropped.
pub fn search_query(terms: &[SearchTerm]) -> Result<String, &'static str> {
    let quoted = |value: &str| format!("\"{}\"", value.replace('"', " "));
    let mut parts = Vec::with_capacity(terms.len());
    for term in terms {
        parts.push(match term {
            SearchTerm::Word(t) | SearchTerm::Phrase(t) => quoted(t),
            SearchTerm::Sender(t) => format!("from:{}", quoted(t)),
            SearchTerm::Recipient(t) => format!("to:{}", quoted(t)),
            SearchTerm::Subject(t) => format!("subject:{}", quoted(t)),
            SearchTerm::HasAttachment(true) => "has:attachment".to_owned(),
            SearchTerm::HasAttachment(false) => "-has:attachment".to_owned(),
            SearchTerm::Unread(true) => "is:unread".to_owned(),
            SearchTerm::Unread(false) => "is:read".to_owned(),
            // To the second, which is the provider's resolution; the grammar's dates are
            // midnights, so nothing is lost at the boundary a person can type.
            SearchTerm::Before(millis) => format!("before:{}", millis / 1000),
            SearchTerm::After(millis) => format!("after:{}", millis / 1000),
            SearchTerm::Location(_) => {
                return Err("this provider does not search by location on Sift's behalf");
            }
        });
    }
    Ok(parts.join(" "))
}

/// One page of the change feed, from a history identifier.
#[must_use]
pub fn history_target(
    from: &str,
    folder: &RemoteFolderId,
    page: Option<&str>,
    page_size: u32,
) -> String {
    let mut target = format!(
        "{USER}/history?startHistoryId={}&maxResults={page_size}&labelId={}",
        encode(from),
        encode(&folder.0)
    );
    if let Some(page) = page {
        target.push_str(&format!("&pageToken={}", encode(page)));
    }
    target
}

/// One envelope. **Metadata only** — the rule this module exists to keep.
#[must_use]
pub fn envelope_target(id: &RemoteMessageId) -> String {
    let headers: Vec<String> = ENVELOPE_HEADERS
        .iter()
        .map(|h| format!("&metadataHeaders={h}"))
        .collect();
    format!(
        "{USER}/messages/{}?format=metadata{}",
        encode(&id.0),
        headers.concat()
    )
}

/// A message's MIME structure, with small parts inline and attachments **by reference**.
///
/// This is the structure-first fetch `docs/mail/sync-engine.md` requires: an attachment
/// arrives as an identifier rather than as bytes, so a message carrying 40 MB costs a few
/// kilobytes until somebody asks for the attachment.
#[must_use]
pub fn structure_target(id: &RemoteMessageId) -> String {
    format!("{USER}/messages/{}?format=full", encode(&id.0))
}

/// A message's whole RFC 5322 source — D-126's one whole-message fetch, asked for only when
/// the person wants FR-9's raw view. Nothing else in this module asks for `format=raw`.
#[must_use]
pub fn source_target(id: &RemoteMessageId) -> String {
    format!("{USER}/messages/{}?format=raw", encode(&id.0))
}

#[must_use]
pub fn attachment_target(id: &RemoteMessageId, attachment: &str) -> String {
    format!(
        "{USER}/messages/{}/attachments/{}",
        encode(&id.0),
        encode(attachment)
    )
}

#[must_use]
pub fn batch_target() -> String {
    "/batch/gmail/v1".to_owned()
}

#[must_use]
pub fn batch_modify_target() -> String {
    format!("{USER}/messages/batchModify")
}

/// The single-message label change. It costs a tenth of the batched call's quota units, so a
/// change naming one message goes here rather than to [`batch_modify_target`] (#346).
#[must_use]
pub fn modify_target(id: &RemoteMessageId) -> String {
    format!("{USER}/messages/{}/modify", encode(&id.0))
}

#[must_use]
pub fn trash_target(id: &RemoteMessageId) -> String {
    format!("{USER}/messages/{}/trash", encode(&id.0))
}

#[must_use]
pub fn untrash_target(id: &RemoteMessageId) -> String {
    format!("{USER}/messages/{}/untrash", encode(&id.0))
}

/// Percent-encode a path or query component.
///
/// Identifiers here are the provider's, not a user's — but a label name is a *user's*, and
/// it reaches [`list_target`] as a folder identifier on some paths. An identifier that could
/// carry a `&` into a query string is a request the caller did not write.
#[must_use]
pub fn encode(value: &str) -> String {
    sift_provider::oauth::form_encode(value)
}
