//! Mailboxes, and the walk and the delta over a folder's messages.

use super::*;

/// A mailbox, as `Mailbox/get` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    /// The mailbox this one is nested beneath — RFC 8621's `parentId` — or `None` at the top.
    pub parent: Option<String>,
}

impl Mailbox {
    /// Whether the server names a role for this mailbox at all — one FR-5 has a special use
    /// for, or one it does not (`all`, `flagged`, `important`, `subscribed`, …). Either way the
    /// mailbox is one of the server's own standard ones, and a sidebar lists it first (#285).
    #[must_use]
    pub fn is_system(&self) -> bool {
        self.role.as_deref().is_some_and(|r| !r.is_empty())
    }

    /// FR-5's special use, through the mailbox's own role — **never** its name.
    #[must_use]
    pub fn special_use(&self) -> Option<SpecialUse> {
        self.role.as_deref().and_then(special_use_of)
    }
}

/// The special use a role names. The role *is* the semantic here, so there is no locale
/// table to be tempted by.
#[must_use]
pub fn special_use_of(role: &str) -> Option<SpecialUse> {
    Some(match role.to_ascii_lowercase().as_str() {
        "inbox" => SpecialUse::Inbox,
        "archive" => SpecialUse::Archive,
        "sent" => SpecialUse::Sent,
        "trash" => SpecialUse::Trash,
        "junk" => SpecialUse::Spam,
        "drafts" => SpecialUse::Drafts,
        _ => return None,
    })
}

/// Every mailbox, with only the properties folder enumeration needs.
#[must_use]
pub fn mailboxes_call(account: &str) -> Value {
    call(
        "Mailbox/get",
        json!({
            "accountId": account,
            "ids": null,
            "properties": ["id", "name", "parentId", "role"],
        }),
        "m",
    )
}

/// Read `Mailbox/get`'s list.
#[must_use]
pub fn parse_mailboxes(arguments: &Value) -> Vec<Mailbox> {
    arguments
        .get("list")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|m| {
                    Some(Mailbox {
                        id: text(m, "id")?,
                        name: text(m, "name").unwrap_or_default(),
                        role: text(m, "role"),
                        parent: text(m, "parentId"),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The walk and the delta.
// ---------------------------------------------------------------------------

/// The newest first, by the server's received time — D-55's authoritative sort key.
pub(super) fn newest_first() -> Value {
    json!([{ "property": "receivedAt", "isAscending": false }])
}

/// The account's current email state, asked for **before** anything is listed.
///
/// An `Email/get` for no identifiers answers with nothing but the state, which is exactly
/// what D-82's cursor-first rule needs and costs nothing else.
#[must_use]
pub fn state_call(account: &str) -> Value {
    call(
        "Email/get",
        json!({ "accountId": account, "ids": [], "properties": ["id"] }),
        "s",
    )
}

/// One page of a folder's walk: the first, or the one after the message `after` — the last
/// one the previous page listed.
///
/// **Anchored on an identifier, never on a numeric position.** The query is live, so a message
/// that leaves the folder between two pages shifts every later one up a place; a walk that
/// asked for "the next page from position N" would then step over the message at the boundary,
/// and that message — unchanged since the walk's state — would never be reported by the delta
/// either. An unchanged message keeps its place relative to the anchor, so the page after the
/// anchor is the page after it whatever left the folder in between. Where the anchor itself
/// left, the server answers `anchorNotFound`, which [`ANCHOR_NOT_FOUND`] names.
#[must_use]
pub fn page_call(account: &str, folder: &RemoteFolderId, after: Option<&str>, limit: u64) -> Value {
    let mut arguments = json!({
        "accountId": account,
        "filter": { "inMailbox": folder.0 },
        "sort": newest_first(),
        "limit": limit,
        "calculateTotal": false,
    });
    match after {
        Some(anchor) => {
            arguments["anchor"] = Value::from(anchor);
            arguments["anchorOffset"] = Value::from(1);
        }
        None => arguments["position"] = Value::from(0),
    }
    call("Email/query", arguments, "q")
}

/// The method error a page anchored on a message no longer in the folder is answered with.
pub const ANCHOR_NOT_FOUND: &str = "anchorNotFound";

/// One page of a walk, as the server answered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub ids: Vec<String>,
    /// The page size the server applied, which may be smaller than the one asked for.
    pub limit: u64,
}

/// Read `Email/query`'s answer.
#[must_use]
pub fn parse_page(arguments: &Value, asked: u64) -> Page {
    Page {
        ids: ids(arguments, "ids"),
        // The server states a limit only where it lowered the one asked for.
        limit: arguments
            .get("limit")
            .and_then(Value::as_u64)
            .filter(|l| *l > 0)
            .map_or(asked, |l| l.min(asked)),
    }
}

/// The delta: what changed since `since`, with the mailbox membership of everything that was
/// created or updated, **in one request** — the second and third calls take the first's
/// answer by back-reference rather than waiting a round trip for it.
#[must_use]
pub fn changes_calls(account: &str, since: &str, max_changes: u64) -> Vec<Value> {
    let membership = |path: &str, tag: &str| {
        call(
            "Email/get",
            json!({
                "accountId": account,
                "#ids": back_reference("c", "Email/changes", path),
                "properties": ["id", "mailboxIds"],
            }),
            tag,
        )
    };
    vec![
        changes_call(account, since, max_changes),
        membership("/created", "cm"),
        membership("/updated", "um"),
    ]
}

/// The changes since `since`, alone — for a server whose `maxCallsInRequest` is too small to
/// carry [`changes_calls`]' three calls, where the membership then follows in
/// [`membership_call`]s of its own.
#[must_use]
pub fn changes_call(account: &str, since: &str, max_changes: u64) -> Value {
    call(
        "Email/changes",
        json!({ "accountId": account, "sinceState": since, "maxChanges": max_changes }),
        "c",
    )
}

/// The mailbox membership of `ids`, named outright rather than by back-reference — a
/// back-reference cannot reach an answer from another request.
#[must_use]
pub fn membership_call(account: &str, ids: &[String], tag: &str) -> Value {
    call(
        "Email/get",
        json!({ "accountId": account, "ids": ids, "properties": ["id", "mailboxIds"] }),
        tag,
    )
}

/// Which messages an `Email/get` answer found in `folder`, and which it did not find at all.
#[must_use]
pub fn membership(arguments: &Value, folder: &RemoteFolderId) -> (Vec<String>, Vec<String>) {
    let mut inside = Vec::new();
    let mut outside = Vec::new();
    if let Some(list) = arguments.get("list").and_then(Value::as_array) {
        for email in list {
            let Some(id) = text(email, "id") else {
                continue;
            };
            let member = email
                .get("mailboxIds")
                .and_then(Value::as_object)
                .is_some_and(|m| m.get(&folder.0).is_some_and(|v| v.as_bool() == Some(true)));
            if member {
                inside.push(id);
            } else {
                outside.push(id);
            }
        }
    }
    outside.extend(ids(arguments, "notFound"));
    (inside, outside)
}
