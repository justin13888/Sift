//! Mutations: the set call, and the patches it carries.

use super::*;

/// A JSON pointer segment: `~` and `/` escaped, which a keyword or a mailbox identifier may
/// otherwise use to reach a property other than the one meant.
#[must_use]
pub fn pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// Whether a tag name is one the protocol can carry as a keyword.
///
/// Keywords are IMAP atoms: printable ASCII with none of the characters IMAP reserves, and
/// never one of the protocol's own `$` keywords, which are states rather than tags. A name
/// outside that set is refused rather than rewritten into one that is not the name the person
/// typed.
#[must_use]
pub fn is_keyword(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('$')
        && name
            .bytes()
            .all(|b| (0x21..0x7f).contains(&b) && !b"(){]%*\"\\".contains(&b))
}

/// One `Email/set` carrying every update and destruction of a batch.
#[must_use]
pub fn set_call(account: &str, update: &serde_json::Map<String, Value>, destroy: &[&str]) -> Value {
    let mut arguments = json!({ "accountId": account });
    if !update.is_empty() {
        arguments["update"] = Value::Object(update.clone());
    }
    if !destroy.is_empty() {
        arguments["destroy"] = json!(destroy);
    }
    call("Email/set", arguments, "u")
}

/// The patch that sets a keyword on or off.
#[must_use]
pub fn keyword_patch(keyword: &str, on: bool) -> (String, Value) {
    (
        format!("keywords/{}", pointer(keyword)),
        if on { Value::Bool(true) } else { Value::Null },
    )
}

/// The patch that adds or removes one mailbox from a message's membership.
#[must_use]
pub fn mailbox_patch(mailbox: &str, member: bool) -> (String, Value) {
    (
        format!("mailboxIds/{}", pointer(mailbox)),
        if member {
            Value::Bool(true)
        } else {
            Value::Null
        },
    )
}

/// The patch that replaces a message's whole membership with one mailbox — a move.
#[must_use]
pub fn only_in(mailbox: &str) -> (String, Value) {
    ("mailboxIds".to_owned(), json!({ mailbox: true }))
}

/// The keyword pair junk reporting sets: one on, its opposite off.
#[must_use]
pub fn junk_patches(junk: bool) -> [(String, Value); 2] {
    [keyword_patch(JUNK, junk), keyword_patch(NOT_JUNK, !junk)]
}
