//! The history identifier, the labels, a folder's listing and the history feed.

use super::*;

/// The account's current history identifier — the cursor a backfill takes **before** it
/// walks, per D-82.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not this provider's profile document.
pub fn parse_history_id(body: &[u8]) -> Result<String, Refusal> {
    json(body)?
        .get("historyId")
        .and_then(scalar)
        .ok_or(Refusal::Malformed(
            "the profile carried no history identifier",
        ))
}

/// The address of the mailbox the token reaches, from the same profile document — D-89.
///
/// `None` where the document does not carry one as text: the address is corroboration, and
/// an answer that cannot corroborate is "unknown" rather than a failed sign-in.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not JSON at all — a captive portal's page, which
/// says nothing about the mailbox.
pub fn parse_email_address(body: &[u8]) -> Result<Option<String>, Refusal> {
    Ok(json(body)?
        .get("emailAddress")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned))
}

/// # Errors
/// [`Refusal::Malformed`] where the answer is not a label list.
pub fn parse_labels(body: &[u8]) -> Result<Vec<Label>, Refusal> {
    let value = json(body)?;
    let labels = value
        .get("labels")
        .and_then(|l| l.as_array())
        .ok_or(Refusal::Malformed("the answer carried no labels"))?;
    Ok(labels
        .iter()
        .filter_map(|l| {
            let id = l.get("id")?.as_str()?.to_owned();
            let name = l
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or(&id)
                .to_owned();
            let system = l.get("type").and_then(|t| t.as_str()) == Some("system");
            Some(Label { id, name, system })
        })
        .collect())
}

/// One page of a message list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Page {
    pub ids: Vec<RemoteMessageId>,
    pub next_page: Option<String>,
}

/// # Errors
/// [`Refusal::Malformed`] where the answer is not a message list.
pub fn parse_list(body: &[u8]) -> Result<Page, Refusal> {
    let value = json(body)?;
    // An empty folder answers with the object and no `messages` key at all, which is a page
    // of nothing rather than a malformed answer.
    let ids = value
        .get("messages")
        .and_then(|m| m.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|m| Some(RemoteMessageId(m.get("id")?.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    Ok(Page {
        ids,
        next_page: value
            .get("nextPageToken")
            .and_then(|t| t.as_str())
            .map(str::to_owned),
    })
}

/// One page of the change feed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryPage {
    pub changes: Vec<Change>,
    pub next_page: Option<String>,
    /// The identifier to resume from once this run of pages is applied.
    pub history_id: Option<String>,
}

/// Read one page of history, in the order the provider reported it.
///
/// **Order is preserved rather than deduplicated.** A message that arrived and was then
/// archived inside one page is two changes, and collapsing them would leave the store
/// holding whichever the collapse happened to keep.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not a history page.
pub fn parse_history(body: &[u8], folder: &RemoteFolderId) -> Result<HistoryPage, Refusal> {
    let value = json(body)?;
    let mut changes = Vec::new();

    for record in value
        .get("history")
        .and_then(|h| h.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        // An arrival. This is the *only* place `Delivered` is produced, which is what FR-23
        // will need three phases from now and cannot reconstruct afterwards.
        for added in array(record, "messagesAdded") {
            if let Some(id) = message_id(added) {
                changes.push(Change::Present {
                    id,
                    provenance: Provenance::Delivered,
                });
            }
        }
        for removed in array(record, "messagesDeleted") {
            if let Some(id) = message_id(removed) {
                changes.push(Change::Removed { id });
            }
        }
        // A label change is one of three things depending on *which* label moved: into this
        // folder, out of it, or a state on another axis.
        for touched in array(record, "labelsAdded") {
            let Some(id) = message_id(touched) else {
                continue;
            };
            changes.push(if mentions(touched, &folder.0) {
                Change::Present {
                    id,
                    provenance: Provenance::Discovered,
                }
            } else {
                Change::FlagsChanged { id }
            });
        }
        for touched in array(record, "labelsRemoved") {
            let Some(id) = message_id(touched) else {
                continue;
            };
            changes.push(if mentions(touched, &folder.0) {
                Change::Removed { id }
            } else {
                Change::FlagsChanged { id }
            });
        }
    }

    Ok(HistoryPage {
        changes,
        next_page: value
            .get("nextPageToken")
            .and_then(|t| t.as_str())
            .map(str::to_owned),
        history_id: value.get("historyId").and_then(scalar),
    })
}

pub(super) fn array<'a>(value: &'a serde_json::Value, key: &str) -> &'a [serde_json::Value] {
    value
        .get(key)
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn message_id(record: &serde_json::Value) -> Option<RemoteMessageId> {
    Some(RemoteMessageId(
        record.get("message")?.get("id")?.as_str()?.to_owned(),
    ))
}

fn mentions(record: &serde_json::Value, label: &str) -> bool {
    array(record, "labelIds")
        .iter()
        .any(|l| l.as_str() == Some(label))
}

/// A history identifier is a number the provider writes as a string in some places and as a
/// number in others. Both are read; neither is converted.
pub(super) fn scalar(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|n| n.to_string()))
}
