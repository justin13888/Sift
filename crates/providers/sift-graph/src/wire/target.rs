//! Targets. Every request Sift makes of this provider is one of these.
//!
//! Each is written relative to the version root, because that is the form a batch takes;
//! [`rooted`] turns one into the form a direct request takes.

use super::*;

/// A relative target, as a direct request sends it.
#[must_use]
pub fn rooted(target: &str) -> String {
    format!("{ROOT}{target}")
}

fn select(fields: &[&str]) -> String {
    format!("$select={}", fields.join(","))
}

/// The signed-in user, asked only for the address fields — D-89.
#[must_use]
pub fn me_target() -> String {
    format!("/me?{}", select(USER_SELECT))
}

/// The account's top-level folders.
#[must_use]
pub fn folders_target() -> String {
    format!(
        "/me/mailFolders?{}&$top={FOLDER_PAGE}",
        select(FOLDER_SELECT)
    )
}

/// The folders directly beneath one folder.
#[must_use]
pub fn child_folders_target(parent: &str) -> String {
    format!(
        "/me/mailFolders/{}/childFolders?{}&$top={FOLDER_PAGE}",
        encode(parent),
        select(FOLDER_SELECT)
    )
}

/// The folder a well-known name denotes on this account.
#[must_use]
pub fn well_known_target(name: &str) -> String {
    format!("/me/mailFolders/{}?$select=id", encode(name))
}

/// The start of a folder's delta walk. Every later page is a link the provider issued.
#[must_use]
pub fn delta_target(folder: &RemoteFolderId) -> String {
    format!(
        "/me/mailFolders/{}/messages/delta?{}",
        encode(&folder.0),
        select(DELTA_SELECT)
    )
}

/// A server-side search across the whole mailbox — FR-21. Identifiers only, one page of at
/// most `limit`.
///
/// `$search` takes the provider's keyword query language, quoted as one value; the value is
/// built by [`search_query`] and nothing a person typed reaches it unfiltered.
#[must_use]
pub fn search_target(query: &str, limit: u32) -> String {
    format!(
        "/me/messages?$search={}&$top={limit}&{}",
        encode(&format!("\"{query}\"")),
        select(SEARCH_SELECT)
    )
}

/// What a search answer is asked to carry: the identifier, and nothing else. Envelopes follow
/// through the batch for the ones the store does not hold.
pub const SEARCH_SELECT: &[&str] = &["id"];

/// FR-20's terms, written in the provider's keyword query language.
///
/// **Only the characters a word is made of survive.** The language has operators, grouping,
/// wildcards and its own quoting inside the quoted `$search` value, and its escaping rules are
/// not ones worth trusting a person's typing to; so each value is cut into runs of letters,
/// digits and the punctuation an address carries, and each run becomes one term. That is also
/// what the local index's tokenizer does with the same text, so the two halves of a search
/// read a query the same way. A value with nothing left in it asks nothing, exactly as it does
/// locally.
///
/// # Errors
/// A term this provider's declared capability does not cover — a phrase, read state, a
/// location or a date. The caller applies those locally and was told not to send them, and
/// refusing is how a term is kept from being silently dropped.
pub fn search_query(terms: &[SearchTerm]) -> Result<String, &'static str> {
    let runs = |value: &str| -> Vec<String> {
        value
            .split(|c: char| !(c.is_alphanumeric() || matches!(c, '@' | '.' | '_' | '-' | '\'')))
            .map(|run| run.trim_matches(|c: char| matches!(c, '.' | '-' | '\'')))
            .filter(|run| !run.is_empty())
            // The language's own `AND`, `OR` and `NOT` are upper case, and its matching is not
            // case-sensitive, so lower case keeps a typed one from being read as an operator.
            .map(str::to_lowercase)
            .collect()
    };
    let mut parts = Vec::with_capacity(terms.len());
    for term in terms {
        let (property, value) = match term {
            SearchTerm::Word(t) => ("", t.as_str()),
            SearchTerm::Sender(t) => ("from:", t.as_str()),
            SearchTerm::Recipient(t) => ("to:", t.as_str()),
            SearchTerm::Subject(t) => ("subject:", t.as_str()),
            // The searchable property is `hasAttachment`, singular: Exchange's searchable
            // properties list names it so, and so does the provider's `$search` property table
            // (whose one example writes the plural, which is the outlier).
            SearchTerm::HasAttachment(want) => {
                parts.push(format!("hasAttachment:{want}"));
                continue;
            }
            SearchTerm::Phrase(_)
            | SearchTerm::Unread(_)
            | SearchTerm::Location(_)
            | SearchTerm::Before(_)
            | SearchTerm::After(_) => {
                return Err("this provider's search does not evaluate that operator");
            }
        };
        parts.extend(
            runs(value)
                .into_iter()
                .map(|run| format!("{property}{run}")),
        );
    }
    Ok(parts.join(" "))
}

/// Read a search answer: the identifiers it names, in its order. A next link is ignored —
/// L-32 is one page — and so is anything that is not an identifier.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not a message collection.
pub fn parse_search(body: &[u8]) -> Result<Vec<RemoteMessageId>, Refusal> {
    let value = json(body)?;
    let items = value
        .get("value")
        .and_then(|v| v.as_array())
        .ok_or(Refusal::Malformed("the answer carried no messages"))?;
    Ok(items
        .iter()
        .filter_map(|m| string(m, "id").map(RemoteMessageId))
        .collect())
}

/// One envelope. **Named fields only** — the rule this module exists to keep.
#[must_use]
pub fn envelope_target(id: &RemoteMessageId) -> String {
    format!("/me/messages/{}?{}", encode(&id.0), select(ENVELOPE_SELECT))
}

/// One message's header block and sender — FR-28's verdict, asked for **one message at a time**
/// because the block costs several envelopes ([`AUTHENTICATION_SELECT`]).
#[must_use]
pub fn authentication_target(id: &RemoteMessageId) -> String {
    format!(
        "/me/messages/{}?{}",
        encode(&id.0),
        select(AUTHENTICATION_SELECT)
    )
}

/// One message's meeting fields — FR-45, asked for **one message at a time**, where its body
/// is fetched.
#[must_use]
pub fn invitation_target(id: &RemoteMessageId) -> String {
    format!(
        "/me/messages/{}?{}",
        encode(&id.0),
        select(INVITATION_SELECT)
    )
}

/// One message's categories, which a tag change has to read before it writes: the provider
/// replaces the list whole rather than adding to it.
#[must_use]
pub fn categories_target(id: &RemoteMessageId) -> String {
    format!("/me/messages/{}?$select=categories", encode(&id.0))
}

/// One message, as a property update addresses it.
#[must_use]
pub fn message_target(id: &RemoteMessageId) -> String {
    format!("/me/messages/{}", encode(&id.0))
}

#[must_use]
pub fn move_target(id: &RemoteMessageId) -> String {
    format!("/me/messages/{}/move", encode(&id.0))
}

#[must_use]
pub fn permanent_delete_target(id: &RemoteMessageId) -> String {
    format!("/me/messages/{}/permanentDelete", encode(&id.0))
}

/// A message's attachments, **described rather than fetched**.
#[must_use]
pub fn attachments_target(id: &RemoteMessageId) -> String {
    format!(
        "/me/messages/{}/attachments?{}",
        encode(&id.0),
        select(ATTACHMENT_SELECT)
    )
}

/// One attachment's bytes, raw.
#[must_use]
pub fn attachment_value_target(id: &RemoteMessageId, attachment: &str) -> String {
    format!(
        "/me/messages/{}/attachments/{}/$value",
        encode(&id.0),
        encode(attachment)
    )
}

/// A message's whole MIME content — D-126's one whole-message fetch, asked for only when the
/// person wants FR-9's raw view.
#[must_use]
pub fn source_target(id: &RemoteMessageId) -> String {
    format!("/me/messages/{}/$value", encode(&id.0))
}

/// One message's body — the part stage 2 chose, and nothing beside it.
#[must_use]
pub fn body_target(id: &RemoteMessageId) -> String {
    format!("/me/messages/{}?$select=body", encode(&id.0))
}

/// The batch envelope. Not a schema endpoint: the requests inside it are.
#[must_use]
pub fn batch_target() -> String {
    rooted("/$batch")
}

/// The preference header a body fetch sends, which decides the representation returned.
#[must_use]
pub fn body_preference(part: &str) -> Option<&'static str> {
    match part {
        BODY_HTML => Some("outlook.body-content-type=\"html\""),
        BODY_TEXT => Some("outlook.body-content-type=\"text\""),
        _ => None,
    }
}

/// The preference header a delta page sends: L-26's page size, as a ceiling the provider
/// may answer below.
#[must_use]
pub fn page_preference(page_size: u32) -> String {
    format!("odata.maxpagesize={page_size}")
}

/// Percent-encode a path component.
///
/// Identifiers here are the provider's, but a folder identifier reaches a path from a stored
/// row, and one that could carry a `/` or a `?` into a target is a request the caller did not
/// write.
#[must_use]
pub fn encode(value: &str) -> String {
    sift_provider::oauth::form_encode(value)
}

/// Turn a paging or delta link the provider issued into a target this adapter will send.
///
/// # Errors
/// [`Refusal::Malformed`] where the link names another host, another scheme, or another
/// version. **The bearer token travels with every request**, so a link that pointed anywhere
/// else would hand it to whoever wrote the link.
pub fn link_target(link: &str) -> Result<String, Refusal> {
    let path = link
        .strip_prefix("https://")
        .and_then(|rest| rest.strip_prefix(API_HOST))
        .ok_or(Refusal::Malformed(
            "a paging link named a host other than the provider's",
        ))?;
    if path.starts_with(&format!("{ROOT}/")) {
        Ok(path.to_owned())
    } else {
        Err(Refusal::Malformed(
            "a paging link left the version this adapter speaks",
        ))
    }
}
