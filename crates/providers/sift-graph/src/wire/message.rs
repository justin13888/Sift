//! A message: its envelope, its authentication verdict, its attachments and its body.

use super::*;

fn address(value: Option<&serde_json::Value>) -> Option<String> {
    value?
        .get("emailAddress")?
        .get("address")?
        .as_str()
        .map(str::to_owned)
}

/// Read a message resource into an envelope.
///
/// # Errors
/// [`Refusal::Malformed`] where the resource carries no identifier.
pub fn parse_envelope(value: &serde_json::Value) -> Result<Envelope, Refusal> {
    let id = string(value, "id").ok_or(Refusal::Malformed("a message carried no identifier"))?;
    Ok(Envelope {
        id: RemoteMessageId(id),
        // The provider's own conversation identifier: FR-11's preference, and D-44's scope.
        thread_id: string(value, "conversationId"),
        // D-44: it narrows and never keys.
        internet_message_id: string(value, "internetMessageId"),
        references: Vec::new(),
        subject: string(value, "subject"),
        from: address(value.get("from")),
        to: array(value, "toRecipients")
            .iter()
            .filter_map(|r| address(Some(r)))
            .collect(),
        cc: array(value, "ccRecipients")
            .iter()
            .filter_map(|r| address(Some(r)))
            .collect(),
        // The server's own received time. D-55 orders on this and never on the sender's.
        received_at_millis: value
            .get("receivedDateTime")
            .and_then(|d| d.as_str())
            .and_then(iso_millis)
            .unwrap_or(0),
        origination_date_millis: value
            .get("sentDateTime")
            .and_then(|d| d.as_str())
            .and_then(iso_millis),
        snippet: string(value, "bodyPreview"),
        // Exactly one location. The capability says so, and a list of one is how the
        // interface spells it.
        folders: string(value, "parentFolderId")
            .map(RemoteFolderId)
            .into_iter()
            .collect(),
        tags: parse_categories(value),
        read: value
            .get("isRead")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        // `complete` is a flag the user has finished with. The flagged axis is the one still
        // asking for attention.
        flagged: value
            .get("flag")
            .and_then(|f| f.get("flagStatus"))
            .and_then(|s| s.as_str())
            == Some("flagged"),
        // The published resource carries no size. Zero is "not stated", which is what the
        // interface's advisory field allows; L-13 bounds the transfer regardless.
        size_estimate: 0,
        attachments: attachment_presence(value),
        // FR-28: read where the resource carries the header block. `ENVELOPE_SELECT` leaves it
        // behind for cost, so an envelope fetch did not ask — which is not a server reporting
        // nothing, and leaves the verdict the open path read (`Adapter::authentication`) where
        // it is stored.
        authentication: if value.get("internetMessageHeaders").is_some() {
            AuthenticationReport::Reported(parse_authentication(value))
        } else {
            AuthenticationReport::Unasked
        },
    })
}

/// FR-20: what the resource's `hasAttachments` says about attachment presence — **only where
/// it says yes**.
///
/// The published property leaves inline attachments out, so `false` means "nothing but body
/// content, or nothing but inline parts", while an open records every part that is not body
/// content, inline images included. Taking `false` as an answer would let the next envelope
/// that names an opened message overwrite what its open recorded, and the row would flip
/// between the two on every sync. So `true` is said and `false` is not: an unopened message
/// keeps the column's default, which is what `false` would have written, and an opened one
/// keeps what its open recorded. A property the answer left out says nothing either.
fn attachment_presence(value: &serde_json::Value) -> Option<bool> {
    value
        .get("hasAttachments")
        .and_then(serde_json::Value::as_bool)
        .filter(|has| *has)
}

/// FR-28: the verdict Exchange Online wrote, out of a message resource carrying
/// `internetMessageHeaders` and `from`.
///
/// The service writes its `Authentication-Results` with no authserv-id and renames every one
/// the message arrived with to `Authentication-Results-Original`, so the one left bearing the
/// name is its own — and only where exactly one is left, with no identifier, is it believed
/// (see `docs/mail/providers/microsoft-graph.md`). A resource without the header block
/// reports none.
#[must_use]
pub fn parse_authentication(value: &serde_json::Value) -> Option<Verdict> {
    let headers = value.get("internetMessageHeaders")?.as_array()?;
    let verdicts: Vec<&str> = headers
        .iter()
        .filter(|h| {
            h.get("name")
                .and_then(|n| n.as_str())
                .is_some_and(|n| n.trim().eq_ignore_ascii_case("Authentication-Results"))
        })
        .filter_map(|h| h.get("value").and_then(|v| v.as_str()))
        .collect();
    let from = address(value.get("from"));
    authres::verdict_of_renaming_server(&verdicts, from.as_deref())
}

/// One attachment as the listing describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub name: Option<String>,
    pub media_type: String,
    pub size: u64,
}

/// One page of an attachment listing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AttachmentPage {
    pub attachments: Vec<Attachment>,
    pub next: Option<String>,
}

/// # Errors
/// [`Refusal::Malformed`] where the answer is not an attachment listing.
pub fn parse_attachments(body: &[u8]) -> Result<AttachmentPage, Refusal> {
    let value = json(body)?;
    let items = value
        .get("value")
        .and_then(|v| v.as_array())
        .ok_or(Refusal::Malformed("the answer carried no attachments"))?;
    let attachments = items
        .iter()
        .filter_map(|a| {
            let kind = a.get("@odata.type").and_then(|t| t.as_str()).unwrap_or("");
            // A reference attachment is a link to a file somewhere else. It has no bytes here
            // to fetch, and fetching the link would be a network request on the sender's
            // behalf — the thing the broker exists to decide.
            if kind.ends_with("referenceAttachment") {
                return None;
            }
            let fallback = if kind.ends_with("itemAttachment") {
                "message/rfc822"
            } else {
                "application/octet-stream"
            };
            Some(Attachment {
                id: string(a, "id")?,
                name: string(a, "name"),
                media_type: string(a, "contentType")
                    .unwrap_or_else(|| fallback.to_owned())
                    .to_ascii_lowercase(),
                size: a
                    .get("size")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
            })
        })
        .collect();
    Ok(AttachmentPage {
        attachments,
        next: next_link(&value)?,
    })
}

/// The body a body fetch answered with, as bytes.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer carries no body.
pub fn parse_body(body: &[u8]) -> Result<Vec<u8>, Refusal> {
    json(body)?
        .get("body")
        .and_then(|b| b.get("content"))
        .and_then(|c| c.as_str())
        .map(|c| c.as_bytes().to_vec())
        .ok_or(Refusal::Malformed("the message carried no body"))
}
