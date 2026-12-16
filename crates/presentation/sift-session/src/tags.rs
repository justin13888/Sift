//! FR-37's tags, by name, as a shell offers them to choose from (#312).
//!
//! A shell that asks a person to type the tag to remove has a typo settle as success: a name
//! the message does not carry is a removal with nothing to do. So the tags a selection
//! carries, and the ones its account already uses, are read here, where both the store and
//! the overlay are in scope, and a shell offers those.
//!
//! **Through the overlay**, like every row a shell draws (D-51). A tag the person just removed
//! is not offered for removal again while the removal is still on its way, and one they just
//! added is.

use sift_app::OpenAccount;
use sift_foundation::identity::LocalId;
use sift_mutations::intent::Intent;

use crate::Session;

impl Session {
    /// Every tag a message in the selection carries, by name, once each, in
    /// [`ordered`]'s order.
    ///
    /// The union rather than the intersection: removing a tag from a selection where only some
    /// messages carry it is a removal from those, and a no-op on the rest. A message no account
    /// holds contributes nothing.
    ///
    /// # Errors
    /// A store could not be read.
    pub fn selection_tags(&self) -> Result<Vec<String>, String> {
        let mut names = Vec::new();
        for &message in &self.app().selection {
            let Some(owner) = self
                .app()
                .owner_of(message)
                .cloned()
                .or_else(|| self.app().owner_of_stored(message))
            else {
                continue;
            };
            let Some((_, account)) = self.app().accounts().find(|(name, _)| **name == owner) else {
                continue;
            };
            names.extend(carried(account, message)?);
        }
        Ok(ordered(names))
    }

    /// Every tag the named account's messages carry, by name, once each, in [`ordered`]'s
    /// order: what *Add Tag…* offers before a person types a new one.
    ///
    /// A tag no stored message carries is not offered. The store keeps a tag's name after its
    /// last message loses it, and offering it would present a tag the provider may no longer
    /// have. A tag a pending intent is adding is offered, so a new one is there to choose for
    /// the next message before the provider has confirmed it.
    ///
    /// # Errors
    /// There is no such account, or its store could not be read.
    pub fn account_tags(&self, account: &str) -> Result<Vec<String>, String> {
        let (_, open) = self
            .app()
            .accounts()
            .find(|(name, _)| *name == account)
            .ok_or_else(|| format!("no account `{account}`"))?;
        let mut stmt = open
            .store
            .store
            .prepare(
                "SELECT t.name FROM tag t
                 WHERE EXISTS (SELECT 1 FROM message_tag mt WHERE mt.tag_id = t.id)",
            )
            .map_err(|e| e.to_string())?;
        let mut names = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        names.extend(
            open.queue
                .entries()
                .iter()
                .filter(|e| e.state.contributes_overlay())
                .filter_map(|e| match &e.intent {
                    Intent::AddTag { name } => Some(name.clone()),
                    _ => None,
                }),
        );
        Ok(ordered(names))
    }
}

/// One message's tags: what the store last heard from the provider, with the pending tag
/// intents applied over it in issue order.
fn carried(account: &OpenAccount, message: LocalId) -> Result<Vec<String>, String> {
    let mut stmt = account
        .store
        .store
        .prepare(
            "SELECT t.name FROM message_tag mt JOIN tag t ON t.id = mt.tag_id
             WHERE mt.message_id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let mut names = stmt
        .query_map([message.to_bytes().to_vec()], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for intent in account.queue.overlay().for_message(message) {
        match intent {
            Intent::AddTag { name } if !names.contains(name) => names.push(name.clone()),
            Intent::RemoveTag { name } => names.retain(|n| n != name),
            _ => {}
        }
    }
    Ok(names)
}

/// Case-insensitive by name, then by the exact name so two spellings keep a stable order, and
/// each exact name once.
fn ordered(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use sift_app::App;
    use sift_foundation::identity::LocalId;

    use crate::Session;

    /// One account, `a`, holding two messages: the first tagged `receipts` and `Travel`, the
    /// second `travel` and `Travel`, with a tag `orphan` no message carries.
    fn tagged() -> (Session, LocalId, LocalId) {
        let mut s = Session::new(App::new());
        s.app_mut().add_account("a", "rich").expect("account");
        let account = s.app_mut().account("a").expect("open");
        let first = LocalId::from_u128(1);
        let second = LocalId::from_u128(2);
        sift_app::insert_message(account, first, "first", 100).expect("insert");
        sift_app::insert_message(account, second, "second", 200).expect("insert");
        for name in ["receipts", "Travel", "travel", "orphan"] {
            account
                .store
                .store
                .execute("INSERT INTO tag (name) VALUES (?1)", [name])
                .expect("tag");
        }
        for (message, name) in [
            (first, "receipts"),
            (first, "Travel"),
            (second, "travel"),
            (second, "Travel"),
        ] {
            account
                .store
                .store
                .execute(
                    "INSERT INTO message_tag (message_id, tag_id)
                     SELECT ?1, id FROM tag WHERE name = ?2",
                    rusqlite::params![message.to_bytes().to_vec(), name],
                )
                .expect("message tag");
        }
        (s, first, second)
    }

    #[test]
    fn a_selection_offers_the_union_of_its_messages_tags_once_each() {
        let (mut s, first, second) = tagged();
        s.app_mut().selection = vec![first, second];
        assert_eq!(
            s.selection_tags().expect("tags"),
            ["receipts", "Travel", "travel"]
        );
        s.app_mut().selection = vec![second];
        assert_eq!(s.selection_tags().expect("tags"), ["Travel", "travel"]);
        s.app_mut().selection = Vec::new();
        assert!(s.selection_tags().expect("tags").is_empty());
    }

    #[test]
    fn a_pending_removal_takes_the_tag_off_and_a_pending_addition_puts_one_on() {
        // D-51: the person's own gesture is what the offer reflects, before any round trip.
        let (mut s, first, _) = tagged();
        s.app_mut().selection = vec![first];
        s.invoke("message.remove-tag", Some("receipts"), false, 1)
            .expect("remove");
        s.invoke("message.add-tag", Some("Invoices"), false, 2)
            .expect("add");
        assert_eq!(s.selection_tags().expect("tags"), ["Invoices", "Travel"]);
        // The account offers the pending addition to add elsewhere. It still offers
        // `receipts`, which the store holds until the provider reports the removal.
        assert_eq!(
            s.account_tags("a").expect("tags"),
            ["Invoices", "receipts", "Travel", "travel"]
        );
    }

    #[test]
    fn an_account_offers_only_the_tags_a_message_carries() {
        let (s, _, _) = tagged();
        assert_eq!(
            s.account_tags("a").expect("tags"),
            ["receipts", "Travel", "travel"]
        );
        assert!(s.account_tags("nobody").is_err());
    }
}
