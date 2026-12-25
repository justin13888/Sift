//! A message: its envelope, its structure and parts, an attachment's bytes and its source.

use super::*;

/// Read a message resource into an envelope.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not a message resource.
pub fn parse_envelope(body: &[u8]) -> Result<Envelope, Refusal> {
    let value = json(body)?;
    envelope_from(&value)
}

fn envelope_from(value: &serde_json::Value) -> Result<Envelope, Refusal> {
    let id = value
        .get("id")
        .and_then(|i| i.as_str())
        .ok_or(Refusal::Malformed("a message carried no identifier"))?;

    let labels: Vec<&str> = array(value, "labelIds")
        .iter()
        .filter_map(|l| l.as_str())
        .collect();

    let header = |name: &str| -> Option<String> {
        value
            .get("payload")?
            .get("headers")?
            .as_array()?
            .iter()
            .find(|h| {
                h.get("name")
                    .and_then(|n| n.as_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            })?
            .get("value")?
            .as_str()
            .map(str::to_owned)
    };

    // D-44's reference chain: `References` in order, with `In-Reply-To` appended where it
    // is not already there. The chain narrows a join; it never keys one.
    let mut references: Vec<String> = header("References")
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    if let Some(parent) = header("In-Reply-To")
        && let Some(parent) = parent.split_whitespace().next()
        && !references.iter().any(|r| r == parent)
    {
        references.push(parent.to_owned());
    }

    // Every header of one name, in the order the message carries them.
    let every = |name: &str| -> Vec<&str> {
        value
            .get("payload")
            .and_then(|p| p.get("headers"))
            .and_then(|h| h.as_array())
            .into_iter()
            .flatten()
            .filter(|h| {
                h.get("name")
                    .and_then(|n| n.as_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            })
            .filter_map(|h| h.get("value").and_then(|v| v.as_str()))
            .collect()
    };
    let from = header("From").as_deref().and_then(rfc5322::address_of);

    Ok(Envelope {
        // FR-28 believes only the topmost, and only where Gmail wrote it.
        authentication: AuthenticationReport::Reported(authres::verdict(
            &every("Authentication-Results"),
            &[AUTHSERV_ID],
            from.as_deref(),
        )),
        unsubscribe: UnsubscribeReport::Reported(unsubscribe::declared(&every("List-Unsubscribe"))),
        id: RemoteMessageId(id.to_owned()),
        thread_id: value
            .get("threadId")
            .and_then(|t| t.as_str())
            .map(str::to_owned),
        internet_message_id: header("Message-ID"),
        references,
        subject: header("Subject"),
        from,
        to: header("To")
            .as_deref()
            .map(rfc5322::addresses_of)
            .unwrap_or_default(),
        cc: header("Cc")
            .as_deref()
            .map(rfc5322::addresses_of)
            .unwrap_or_default(),
        // The server's own received time. D-55 orders on this and never on the `Date`
        // header, which is the sender's and can say anything at all.
        received_at_millis: value
            .get("internalDate")
            .and_then(scalar)
            .and_then(|d| d.parse().ok())
            .unwrap_or(0),
        origination_date_millis: header("Date")
            .as_deref()
            .and_then(rfc5322::parse_date_millis)
            .and_then(|m| u64::try_from(m).ok()),
        snippet: value
            .get("snippet")
            .and_then(|s| s.as_str())
            .map(str::to_owned),
        folders: labels
            .iter()
            .filter(|l| crate::label::is_system_location(l))
            .map(|l| RemoteFolderId((*l).to_owned()))
            .collect(),
        // Everything that is neither a place nor an axis another field already owns. These
        // are provider identifiers rather than names: FR-37's affordance shows names, and
        // resolving one to the other needs the label set the adapter holds.
        tags: labels
            .iter()
            .filter(|l| {
                !crate::label::is_system_location(l)
                    && !matches!(
                        crate::label::system_axis(l),
                        crate::label::Axis::ClaimedElsewhere
                    )
            })
            .map(|l| (*l).to_owned())
            .collect(),
        // The *presence* of the unread label means unread, so read is its absence.
        read: !labels.contains(&crate::label::UNREAD),
        flagged: labels.contains(&crate::label::STARRED),
        size_estimate: value
            .get("sizeEstimate")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        // The metadata form carries no structure to read it from, so the account declares
        // presence known only from an opened body.
        attachments: None,
    })
}

/// One part of a message's MIME structure, as the provider describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The provider's own part identifier, which is what [`crate::Gmail::fetch_part`] takes.
    pub id: String,
    pub mime_type: String,
    pub filename: Option<String>,
    /// Present where the bytes came inline.
    pub inline: Option<Vec<u8>>,
    /// Present where they did not, and must be asked for separately.
    pub attachment: Option<String>,
    pub size: u64,
}

/// Flatten a message's payload into its parts.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer carries no payload.
pub fn parse_structure(body: &[u8]) -> Result<Vec<Part>, Refusal> {
    let value = json(body)?;
    let payload = value
        .get("payload")
        .ok_or(Refusal::Malformed("the message carried no structure"))?;
    let mut out = Vec::new();
    flatten(payload, &mut out);
    Ok(out)
}

fn flatten(node: &serde_json::Value, out: &mut Vec<Part>) {
    let id = node
        .get("partId")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_owned();
    let body = node.get("body");
    out.push(Part {
        id,
        mime_type: node
            .get("mimeType")
            .and_then(|m| m.as_str())
            .unwrap_or("application/octet-stream")
            .to_owned(),
        filename: node
            .get("filename")
            .and_then(|f| f.as_str())
            .filter(|f| !f.is_empty())
            .map(str::to_owned),
        inline: body
            .and_then(|b| b.get("data"))
            .and_then(|d| d.as_str())
            .and_then(|d| decode_base64url(d).ok()),
        attachment: body
            .and_then(|b| b.get("attachmentId"))
            .and_then(|a| a.as_str())
            .map(str::to_owned),
        size: body
            .and_then(|b| b.get("size"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    });
    for child in array(node, "parts") {
        flatten(child, out);
    }
}

/// Decode the URL-safe, unpadded base64 the provider returns bodies in.
///
/// # Errors
/// [`Refusal::Malformed`] on anything that is not that encoding.
pub fn decode_base64url(value: &str) -> Result<Vec<u8>, Refusal> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value.trim_end_matches('='))
        .map_err(|_| Refusal::Malformed("a body was not URL-safe base64"))
}

/// The bytes of an attachment, out of the attachment resource.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not an attachment resource.
pub fn parse_attachment(body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let value = json(body)?;
    let data = value
        .get("data")
        .and_then(|d| d.as_str())
        .ok_or(Refusal::Malformed("the attachment carried no data"))?;
    decode_base64url(data)
}

/// The bytes of a message's source, out of the `format=raw` message resource.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer carries no source.
pub fn parse_source(body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let value = json(body)?;
    let raw = value
        .get("raw")
        .and_then(|d| d.as_str())
        .ok_or(Refusal::Malformed("the message carried no source"))?;
    decode_base64url(raw)
}
