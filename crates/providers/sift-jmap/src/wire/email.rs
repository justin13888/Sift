//! Envelopes and structure: what a message is read as, without its body.

use super::*;

/// The properties an envelope is built from. **No body value is among them**: "Sift MUST
/// NOT fetch whole messages" is a claim about requests, and this list is where it is kept.
pub const ENVELOPE_PROPERTIES: &[&str] = &[
    "id",
    "threadId",
    "mailboxIds",
    "keywords",
    "size",
    "receivedAt",
    "sentAt",
    "messageId",
    "inReplyTo",
    "references",
    "subject",
    "from",
    "to",
    // FR-20's recipient operator covers everyone the message was visibly sent to (#289).
    "cc",
    "preview",
    // FR-20's `has:attachment`, recorded at ingest so it is answered offline.
    "hasAttachment",
    AUTHENTICATION_RESULTS,
    LIST_UNSUBSCRIBE,
];

/// Every `Authentication-Results` header, decoded and in the order the message carries them
/// (RFC 8621's `:all` form). FR-28 believes only the topmost, and only where the account's
/// own server wrote it.
pub const AUTHENTICATION_RESULTS: &str = "header:Authentication-Results:asText:all";

/// Every `List-Unsubscribe` header, **raw**. RFC 8621 lets a server refuse this header as text,
/// and its own parsed form drops the comments and the bounds [`unsubscribe::declared`] applies.
pub const LIST_UNSUBSCRIBE: &str = "header:List-Unsubscribe:asRaw:all";

/// Envelopes for `ids`.
#[must_use]
pub fn envelopes_call(account: &str, ids: &[RemoteMessageId]) -> Value {
    let ids: Vec<&str> = ids.iter().map(|i| i.0.as_str()).collect();
    call(
        "Email/get",
        json!({ "accountId": account, "ids": ids, "properties": ENVELOPE_PROPERTIES }),
        "e",
    )
}

/// Keywords this adapter reads as a state of its own rather than as a tag.
pub(super) const SEEN: &str = "$seen";
const FLAGGED: &str = "$flagged";
pub(super) const JUNK: &str = "$junk";
pub(super) const NOT_JUNK: &str = "$notjunk";

/// Read one envelope.
///
/// `server` is the authserv-id FR-28 believes: the host the account was added at, which is the
/// name a self-hosted server writes on the verdicts it adds. A server that writes another name
/// is believed by none of them, which D-11 reads as the strictest origin.
///
/// # Errors
/// [`Refusal::Malformed`] where the email carries no identifier.
pub fn parse_envelope(email: &Value, server: &str) -> Result<Envelope, Refusal> {
    let id = text(email, "id").ok_or(Refusal::Malformed("an email carried no identifier"))?;
    let keywords: Vec<&str> = email
        .get("keywords")
        .and_then(Value::as_object)
        .map(|k| {
            k.iter()
                .filter(|(_, v)| v.as_bool() == Some(true))
                .map(|(k, _)| k.as_str())
                .collect()
        })
        .unwrap_or_default();
    let has = |keyword: &str| keywords.iter().any(|k| k.eq_ignore_ascii_case(keyword));
    // The protocol carries message identifiers without their angle brackets; the header
    // carries them with. D-44 compares against the header form, so that is what is stored.
    let bracketed = |id: &str| format!("<{id}>");
    let mut references: Vec<String> = ids(email, "references")
        .iter()
        .map(|r| bracketed(r))
        .collect();
    for parent in ids(email, "inReplyTo").iter().take(1) {
        let parent = bracketed(parent);
        if !references.contains(&parent) {
            references.push(parent);
        }
    }
    let addresses = |key: &str| -> Vec<String> {
        email
            .get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| text(x, "email")).collect())
            .unwrap_or_default()
    };
    let millis = |key: &str| email.get(key).and_then(Value::as_str).and_then(utc_millis);
    let from = addresses("from").into_iter().next();
    let every = |property: &str| -> Option<Vec<&str>> {
        let headers = email.get(property)?.as_array()?;
        Some(headers.iter().filter_map(Value::as_str).collect())
    };
    Ok(Envelope {
        authentication: AuthenticationReport::Reported(authres::verdict(
            &every(AUTHENTICATION_RESULTS).unwrap_or_default(),
            &[server],
            from.as_deref(),
        )),
        // A server that left the property out has said nothing, which leaves what is held.
        unsubscribe: every(LIST_UNSUBSCRIBE).map_or(UnsubscribeReport::Unasked, |headers| {
            UnsubscribeReport::Reported(unsubscribe::declared(&headers))
        }),
        id: RemoteMessageId(id),
        thread_id: text(email, "threadId"),
        internet_message_id: ids(email, "messageId").first().map(|m| bracketed(m)),
        references,
        subject: text(email, "subject"),
        from,
        to: addresses("to"),
        cc: addresses("cc"),
        // The server's own received time; D-55 orders on this and never on the sender's.
        received_at_millis: millis("receivedAt").unwrap_or(0),
        origination_date_millis: millis("sentAt"),
        snippet: text(email, "preview"),
        folders: email
            .get("mailboxIds")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter(|(_, v)| v.as_bool() == Some(true))
                    .map(|(k, _)| RemoteFolderId(k.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        // A keyword that is not one of the protocol's own `$` keywords is a tag the person
        // or another client applied — FR-37.
        tags: keywords
            .iter()
            .filter(|k| !k.starts_with('$'))
            .map(|k| (*k).to_owned())
            .collect(),
        read: has(SEEN),
        flagged: has(FLAGGED),
        size_estimate: email.get("size").and_then(Value::as_u64).unwrap_or(0),
        // RFC 8621's own property, asked with every envelope. A server that left it out has
        // said nothing, which leaves what an open recorded where it is.
        attachments: email.get("hasAttachment").and_then(Value::as_bool),
    })
}

/// A message's structure, without any part's bytes.
#[must_use]
pub fn structure_call(account: &str, id: &RemoteMessageId) -> Value {
    call(
        "Email/get",
        json!({
            "accountId": account,
            "ids": [id.0],
            "properties": ["id", "bodyStructure"],
            "bodyProperties": ["partId", "blobId", "type", "name", "size", "subParts"],
        }),
        "b",
    )
}

/// The blob that holds a message's whole RFC 5322 source, and its size — D-126.
///
/// Asked only when the person wants FR-9's raw view. The size comes with the blob so the bound
/// is checked before the download, not after it.
#[must_use]
pub fn source_call(account: &str, id: &RemoteMessageId) -> Value {
    call(
        "Email/get",
        json!({
            "accountId": account,
            "ids": [id.0],
            "properties": ["id", "blobId", "size"],
        }),
        "r",
    )
}

/// The source blob of `id` and the size the server states for it, out of a
/// [`source_call`]'s answer.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer lists no such message, or one with no blob.
pub fn parse_source(arguments: &Value, id: &RemoteMessageId) -> Result<(String, u64), Refusal> {
    let email = arguments
        .get("list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|e| text(e, "id").as_deref() == Some(id.0.as_str()))
        .ok_or(Refusal::Malformed("the server listed no such message"))?;
    let blob = text(email, "blobId").ok_or(Refusal::Malformed("the message carried no blob"))?;
    Ok((blob, email.get("size").and_then(Value::as_u64).unwrap_or(0)))
}

/// The leaves of a body structure, in document order.
///
/// A part's identifier is its **blob**, which is what the download endpoint takes: fetching
/// a part is then one request rather than a structure fetch and a download.
#[must_use]
pub fn parse_structure(arguments: &Value) -> Vec<PartDescriptor> {
    fn walk(part: &Value, out: &mut Vec<PartDescriptor>, depth: usize) {
        // The structure is the sender's; its depth is bounded here rather than trusted.
        if depth > 32 {
            return;
        }
        if let Some(children) = part.get("subParts").and_then(Value::as_array) {
            for child in children {
                walk(child, out, depth + 1);
            }
            return;
        }
        let media_type = text(part, "type").unwrap_or_default().to_ascii_lowercase();
        if media_type.starts_with("multipart/") {
            return;
        }
        let Some(blob) = text(part, "blobId") else {
            return;
        };
        out.push(PartDescriptor {
            id: blob,
            media_type,
            filename: text(part, "name"),
            size: part.get("size").and_then(Value::as_u64).unwrap_or(0),
        });
    }
    let mut out = Vec::new();
    if let Some(root) = arguments
        .get("list")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|e| e.get("bodyStructure"))
    {
        walk(root, &mut out, 0);
    }
    out
}

/// The download path for one blob.
///
/// Every substituted value is percent-encoded, so a blob identifier cannot add a path
/// segment, a query or a fragment to the address the credential is sent to.
#[must_use]
pub fn download_target(template: &str, account: &str, blob: &str) -> String {
    template
        .replace("{accountId}", &percent_encode(account))
        .replace("{blobId}", &percent_encode(blob))
        .replace("{name}", "part")
        .replace("{type}", &percent_encode("application/octet-stream"))
}

/// Percent-encode everything outside RFC 3986's unreserved set.
#[must_use]
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
