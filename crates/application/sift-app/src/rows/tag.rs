//! Whether a message carries a tag, and whether two names are one tag (#476).
//!
//! The one place either is decided. A name comes from a person who typed it, from an intent that
//! is pending, and from a server that may have returned it in another form, so comparing them as
//! text answers wrongly. What makes two names one tag is the account's to declare
//! ([`TagIdentity`]), and *not known* is an answer.

use sift_foundation::identity::LocalId;
use sift_foundation::normalize::for_display;
use sift_mutations::intent::Intent;
use sift_provider::capability::TagIdentity;

use crate::OpenAccount;

/// Whether `a` and `b`, as a gesture takes them, name one tag on `account`. `None` where the
/// account has not said.
///
/// Compared in the form the store keeps, so a name typed in another normalization form is the
/// one it is stored as.
#[must_use]
pub fn same_tag(account: &OpenAccount, a: &str, b: &str) -> Option<bool> {
    same(account.capabilities.tag_identity, a, b)
}

fn same(identity: TagIdentity, a: &str, b: &str) -> Option<bool> {
    identity.same(for_display(a).as_str(), for_display(b).as_str())
}

/// The value a stored name stands for. The store keeps each tag's name in [`for_display`]'s
/// form, isolated, and a gesture names the tag without the isolation.
#[must_use]
pub fn tag_value(stored: &str) -> &str {
    stored
        .strip_prefix('\u{2068}')
        .and_then(|s| s.strip_suffix('\u{2069}'))
        .unwrap_or(stored)
}

/// Whether the store has `message` carry `tag`: the provider's last word. `None` where that is
/// not known, or could not be read.
pub(super) fn stored(
    store: &rusqlite::Connection,
    identity: TagIdentity,
    message: LocalId,
    tag: &str,
) -> Option<bool> {
    let mut stmt = store
        .prepare_cached(
            "SELECT t.name FROM message_tag mt JOIN tag t ON t.id = mt.tag_id
             WHERE mt.message_id = ?1",
        )
        .ok()?;
    let names = stmt
        .query_map([message.to_bytes().to_vec()], |r| r.get::<_, String>(0))
        .ok()?;
    let mut carried = Some(false);
    for name in names {
        match same(identity, tag_value(&name.ok()?), tag) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => carried = None,
        }
    }
    carried
}

/// Whether a message `carried` or not carries `tag` once all that is `pending` on it is applied,
/// each in its turn (D-51).
pub(super) fn after_pending(
    identity: TagIdentity,
    pending: &[Intent],
    tag: &str,
    carried: Option<bool>,
) -> Option<bool> {
    pending.iter().fold(carried, |carried, intent| {
        let (name, leaves) = match intent {
            Intent::AddTag { name } => (name, Some(true)),
            Intent::RemoveTag { name } => (name, Some(false)),
            _ => return carried,
        };
        match same(identity, name, tag) {
            Some(true) => leaves,
            Some(false) => carried,
            // It may be this tag or another. Either way it changes nothing already so.
            None => carried.filter(|_| carried == leaves),
        }
    })
}
