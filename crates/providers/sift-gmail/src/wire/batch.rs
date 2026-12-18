//! The batch endpoint.

use super::*;

/// The boundary Sift writes on a batch request.
///
/// Fixed rather than random: it is not a security boundary, and a fixed one makes a fixture
/// byte-comparable. Chosen so that no JSON, header or identifier can contain it.
pub const BATCH_BOUNDARY: &str = "sift-batch-Zm9vYmFy";

/// Build a batch of `GET`s.
#[must_use]
pub fn batch_request_body(targets: &[String]) -> Vec<u8> {
    let mut out = String::new();
    for (index, target) in targets.iter().enumerate() {
        out.push_str(&format!("--{BATCH_BOUNDARY}\r\n"));
        out.push_str("Content-Type: application/http\r\n");
        out.push_str(&format!("Content-ID: <item-{index}>\r\n\r\n"));
        out.push_str(&format!("GET {target}\r\n\r\n"));
    }
    out.push_str(&format!("--{BATCH_BOUNDARY}--\r\n"));
    out.into_bytes()
}

#[must_use]
pub fn batch_content_type() -> String {
    format!("multipart/mixed; boundary={BATCH_BOUNDARY}")
}

/// One answer inside a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchItem {
    /// The index of the request this answers, read from its `Content-ID`.
    ///
    /// **Read rather than assumed**: the provider does not promise batch parts come back in
    /// the order they were sent, and matching on position would silently attach one
    /// message's envelope to another's identifier.
    pub index: Option<usize>,
    pub status: u16,
    pub body: Vec<u8>,
}

/// The boundary out of a `Content-Type`.
#[must_use]
pub fn boundary_of(content_type: &str) -> Option<String> {
    let at = content_type.to_ascii_lowercase().find("boundary=")?;
    let rest = content_type[at + "boundary=".len()..].trim();
    let rest = rest.split(';').next()?.trim();
    Some(rest.trim_matches('"').to_owned())
}

/// Split a multipart batch answer into its parts.
#[must_use]
pub fn parse_batch(body: &[u8], boundary: &str) -> Vec<BatchItem> {
    let text = String::from_utf8_lossy(body);
    let separator = format!("--{boundary}");
    let mut out = Vec::new();
    for segment in text.split(&separator).skip(1) {
        let segment = segment.trim_start_matches("\r\n").trim_start_matches('\n');
        if segment.starts_with("--") {
            break;
        }
        let Some((part_headers, embedded)) = split_head(segment) else {
            continue;
        };
        let index = part_headers
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("content-id:"))
            .and_then(|l| {
                let value = l.split_once(':')?.1.trim();
                let digits: String = value.chars().filter(char::is_ascii_digit).collect();
                digits.parse().ok()
            });
        let Some((embedded_head, embedded_body)) = split_head(embedded) else {
            continue;
        };
        let status = embedded_head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        out.push(BatchItem {
            index,
            status,
            body: embedded_body.trim_end().as_bytes().to_vec(),
        });
    }
    out
}

/// Split at the first blank line, tolerating both line endings.
fn split_head(text: &str) -> Option<(&str, &str)> {
    let (at, width) = match (text.find("\r\n\r\n"), text.find("\n\n")) {
        (Some(a), Some(b)) if b < a => (b, 2),
        (Some(a), _) => (a, 4),
        (None, Some(b)) => (b, 2),
        (None, None) => return None,
    };
    Some((&text[..at], &text[at + width..]))
}

/// The body of a batched label change.
#[must_use]
pub fn batch_modify_body(ids: &[RemoteMessageId], add: &[String], remove: &[String]) -> Vec<u8> {
    let value = serde_json::json!({
        "ids": ids.iter().map(|i| i.0.clone()).collect::<Vec<_>>(),
        "addLabelIds": add,
        "removeLabelIds": remove,
    });
    serde_json::to_vec(&value).unwrap_or_default()
}

/// The body of a single-message label change: the batched body without the identifiers,
/// which the path carries instead.
#[must_use]
pub fn modify_body(add: &[String], remove: &[String]) -> Vec<u8> {
    let value = serde_json::json!({
        "addLabelIds": add,
        "removeLabelIds": remove,
    });
    serde_json::to_vec(&value).unwrap_or_default()
}
