//! Answers: refusals and the primitives every answer is read with, folders, the delta and
//! categories.

use super::*;

pub(super) fn json(bytes: &[u8]) -> Result<serde_json::Value, Refusal> {
    serde_json::from_slice(bytes).map_err(|_| Refusal::Malformed("the answer was not JSON"))
}

fn error_field<'a>(value: &'a serde_json::Value, field: &str) -> Option<&'a str> {
    value.get("error")?.get(field)?.as_str()
}

/// Read the provider's own error document.
///
/// D-88's classifier turns on this distinction: a **well-formed** provider error is
/// authoritative, and anything that does not parse as one is evidence about the network
/// rather than about the account.
#[must_use]
pub fn refusal(status: u16, body: &[u8]) -> Refusal {
    let message = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| error_field(&v, "message").map(str::to_owned))
        .unwrap_or_else(|| "the provider refused and did not say why".to_owned());
    Refusal::Denied { status, message }
}

/// The error codes by which the provider says a delta link's state is gone.
const SYNC_STATE_GONE: &[&str] = &["syncstatenotfound", "syncstateinvalid", "resyncrequired"];

/// Whether a refused delta page means the stored link has expired.
///
/// **410 always does**, and so does any status whose well-formed error names the sync state.
/// A 404 does **not**, on its own: that is the folder being gone, which is D-83's retirement
/// rather than a cursor to recover.
#[must_use]
pub fn delta_link_expired(status: u16, body: &[u8]) -> bool {
    if status == 410 {
        return true;
    }
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| error_field(&v, "code").map(str::to_ascii_lowercase))
        .is_some_and(|code| SYNC_STATE_GONE.contains(&code.as_str()))
}

pub(super) fn string(value: &serde_json::Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(str::to_owned)
}

/// The address of the mailbox the token reaches, from the signed-in user's profile — D-89.
///
/// `mail` first, because it is the mailbox's own address; the sign-in name only where `mail`
/// is absent, which is how a personal account answers. A sign-in name that is not shaped like
/// an address — no `@`, or the `#EXT#` form a guest's name takes in a directory it was invited
/// to — is not one, and is read as unknown: the address is corroboration, and an answer that
/// cannot corroborate is "unknown" rather than a failed sign-in.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not JSON at all — a captive portal's page, which
/// says nothing about the mailbox.
pub fn parse_mailbox_address(body: &[u8]) -> Result<Option<String>, Refusal> {
    let value = json(body)?;
    let field = |key: &str| {
        string(&value, key)
            .map(|a| a.trim().to_owned())
            .filter(|a| a.contains('@') && !a.contains('#'))
    };
    Ok(field("mail").or_else(|| field("userPrincipalName")))
}

pub(super) fn array<'a>(value: &'a serde_json::Value, key: &str) -> &'a [serde_json::Value] {
    value
        .get(key)
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// One page of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderPage {
    pub folders: Vec<Folder>,
    /// The next page, as a target this adapter will send.
    pub next: Option<String>,
}

/// # Errors
/// [`Refusal::Malformed`] where the answer is not a folder listing, or where its paging link
/// leaves the provider.
pub fn parse_folders(body: &[u8]) -> Result<FolderPage, Refusal> {
    let value = json(body)?;
    let items = value
        .get("value")
        .and_then(|v| v.as_array())
        .ok_or(Refusal::Malformed("the answer carried no folders"))?;
    let folders = items
        .iter()
        .filter_map(|f| {
            let id = string(f, "id")?;
            Some(Folder {
                display_name: string(f, "displayName").unwrap_or_else(|| id.clone()),
                parent: string(f, "parentFolderId"),
                children: f
                    .get("childFolderCount")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                id,
            })
        })
        .collect();
    Ok(FolderPage {
        folders,
        next: next_link(&value)?,
    })
}

pub(super) fn next_link(value: &serde_json::Value) -> Result<Option<String>, Refusal> {
    value
        .get("@odata.nextLink")
        .and_then(|l| l.as_str())
        .map(link_target)
        .transpose()
}

/// The identifier a well-known name answered with.
#[must_use]
pub fn parse_folder_id(value: &serde_json::Value) -> Option<String> {
    string(value, "id")
}

/// One page of a delta walk.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeltaPage {
    pub changes: Vec<Change>,
    /// The next page of this round, where one follows.
    pub next: Option<String>,
    /// The link that starts the next round, where this page ended one.
    pub delta: Option<String>,
}

/// Read one page of a folder's delta, in the order the provider reported it.
///
/// `live` says whether the folder has finished its first round. That is the whole of the
/// provenance rule here: **the first round discovers, and only a later round delivers** —
/// FR-23 defines new mail as delivered, and a first round that delivered would announce the
/// user's entire mailbox the first time they added an account.
///
/// A later round cannot tell an arrival from a change to a message already held: the provider
/// reports both as the message, with no word for which. So each is reported **twice** —
/// present, so an arrival is inserted, and flags-changed, so the envelope of one already held
/// is fetched again and its read and flagged state is not left stale. Applying both is safe
/// for the reason every reapplication is: the store keeps the provenance a message first
/// arrived with, and a presence of something already held is an update.
///
/// **Order is preserved rather than deduplicated.** A message that left and came back inside
/// one page is two changes, and collapsing them would keep whichever the collapse chose.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not a delta page, where it ends neither in a
/// next link nor a delta link, or where either link leaves the provider.
pub fn parse_delta(body: &[u8], live: bool) -> Result<DeltaPage, Refusal> {
    let value = json(body)?;
    let items = value
        .get("value")
        .and_then(|v| v.as_array())
        .ok_or(Refusal::Malformed("the answer carried no delta"))?;
    let mut changes = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = string(item, "id").map(RemoteMessageId) else {
            continue;
        };
        // Deleted and moved-out look the same from inside the folder, and are the same to it:
        // the message is no longer here. Under unstable identifiers a move is exactly this
        // plus an arrival somewhere else, and D-44 is what rejoins the two.
        if item.get("@removed").is_some() {
            changes.push(Change::Removed { id });
        } else if live {
            changes.push(Change::Present {
                id: id.clone(),
                provenance: Provenance::Delivered,
            });
            changes.push(Change::FlagsChanged { id });
        } else {
            changes.push(Change::Present {
                id,
                provenance: Provenance::Discovered,
            });
        }
    }
    let next = next_link(&value)?;
    let delta = value
        .get("@odata.deltaLink")
        .and_then(|l| l.as_str())
        .map(link_target)
        .transpose()?;
    if next.is_none() && delta.is_none() {
        return Err(Refusal::Malformed(
            "a delta page ended in neither a next link nor a delta link",
        ));
    }
    Ok(DeltaPage {
        changes,
        next,
        delta,
    })
}

/// A message resource's categories — the tag axis, by name.
#[must_use]
pub fn parse_categories(value: &serde_json::Value) -> Vec<String> {
    array(value, "categories")
        .iter()
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect()
}
